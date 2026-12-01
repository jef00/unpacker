//! RAR backend, on top of `rars`: a RAR reader in pure Rust (RAR 1.3 up to
//! RAR 7), so no C++ compiler and no UnRAR source in the build.
//!
//! - Every part of the set is parsed up front (`ReadSession` derives an
//!   encryption key once for the whole set). A `.rar.001` byte split is read
//!   through `MultiReader` like ZIP and 7z do: no joined temporary copy.
//! - `rars` hands each file to a writer of ours and *flushes* it only after
//!   all data is written and the checksum has passed. That flush is where our
//!   [`TempPath`] is renamed into place, so a CRC error or wrong password
//!   never leaves a half-written file that looks finished.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use rars::{
    Archive, ArchiveMemberMeta, ArchiveReadOptions, ErrorKind, ExtractedEntryMeta,
    extract_volumes_with_links, filename, read_session::ReadSession, test_volumes_with_options,
};

use super::output::{EntryInfo, Plan, TempPath, plan_entry};
use super::{Entry, Extractor, Options, Progress};
use crate::discovery::{Scheme, VolumeSet};
use crate::error::{Error, Result};
use crate::multi_reader::MultiReader;

const BUFFER_SIZE: usize = 256 * 1024;
/// How often the watcher passes the byte count on as progress.
const WATCH_INTERVAL: Duration = Duration::from_millis(200);

pub struct RarExtractor {
    /// One parsed archive per volume, in order (one for a byte split).
    volumes: Vec<Archive>,
    password: Option<Vec<u8>>,
    /// What the next part would be called, for "part X is missing".
    next_part: Option<String>,
    /// Unpacked size by raw entry name, for the progress bar: the
    /// extraction callback doesn't carry it.
    sizes: HashMap<Vec<u8>, u64>,
}

impl RarExtractor {
    pub fn new(set: &VolumeSet, password: Option<&str>) -> Result<Self> {
        let password = password.map(|p| p.as_bytes().to_vec());
        let next_part = set.next_part_name();
        let options = ArchiveReadOptions::with_optional_password(password.as_deref());
        let mut session = ReadSession::new(options);
        let given = password.is_some();
        let fail = |e: rars::Error| convert(e, given, next_part.as_deref());

        let volumes = match set.scheme {
            Scheme::Split => vec![
                session
                    .read_reader(MultiReader::open(&set.parts)?)
                    .map_err(fail)?,
            ],
            _ => set
                .parts
                .iter()
                .map(|part| session.read_path(part).map_err(fail))
                .collect::<Result<_>>()?,
        };

        // A file that runs on past the last part we have: the next part is
        // missing. Say so now, before anything is written.
        let cut_off = volumes
            .last()
            .and_then(|last| last.members().last())
            .is_some_and(|m| m.meta.is_split_after);
        if cut_off {
            return Err(missing_part(next_part.as_deref()));
        }

        let sizes = volumes
            .iter()
            .flat_map(Archive::members)
            .filter(|m| !m.meta.is_split_before)
            .map(|m| (m.meta.name, m.meta.unpacked_size))
            .collect();
        Ok(Self {
            volumes,
            password,
            next_part,
            sizes,
        })
    }

    /// Every file and folder once (not once per volume it spans).
    fn members(&self) -> impl Iterator<Item = ArchiveMemberMeta> + '_ {
        self.volumes
            .iter()
            .flat_map(Archive::members)
            .filter(|m| !m.meta.is_split_before)
            .map(|m| {
                let name = m
                    .decoded_name(None)
                    .map_or_else(|_| m.meta.name_lossy(), |n| lossy(&n));
                let mut meta = m.meta;
                meta.name = name.into_bytes();
                meta
            })
    }
}

impl Extractor for RarExtractor {
    fn test(&mut self) -> Result<()> {
        if self.password.is_none() && self.needs_password()? {
            return Err(Error::PasswordRequired);
        }
        let options = ArchiveReadOptions::with_optional_password(self.password.as_deref());
        test_volumes_with_options(&self.volumes, options)
            .map_err(|e| convert(e, self.password.is_some(), self.next_part.as_deref()))
    }

    fn list(&mut self) -> Result<Vec<Entry>> {
        Ok(self
            .members()
            .map(|m| Entry {
                name: m.name_lossy(),
                size: m.unpacked_size,
                is_dir: m.is_directory,
                encrypted: m.is_encrypted,
            })
            .collect())
    }

    fn needs_password(&mut self) -> Result<bool> {
        Ok(self.members().any(|m| m.is_encrypted))
    }

    fn extract(&mut self, dest: &Path, opts: &Options, progress: &mut dyn Progress) -> Result<()> {
        // Headers are already parsed: ask for the password before writing anything.
        if self.password.is_none() && self.needs_password()? {
            return Err(Error::PasswordRequired);
        }

        let written = Arc::new(AtomicU64::new(0));
        // Our own error from inside a writer (e.g. the rename failed), which
        // `rars` can only pass back as a plain I/O error.
        let failure: Arc<Mutex<Option<Error>>> = Arc::default();
        // Shared by the extraction callbacks and the progress watcher.
        let progress = Mutex::new(progress);
        let done = AtomicBool::new(false);

        let result = thread::scope(|scope| {
            let watcher = scope.spawn(|| {
                let mut reported = 0;
                loop {
                    let finished = done.load(Ordering::Acquire);
                    let now = written.load(Ordering::Relaxed);
                    if now > reported {
                        lock(&progress).bytes_written(now - reported);
                        reported = now;
                    }
                    if finished {
                        break;
                    }
                    thread::park_timeout(WATCH_INTERVAL);
                }
            });

            let options = ArchiveReadOptions::with_optional_password(self.password.as_deref());
            let result = extract_volumes_with_links(
                &self.volumes,
                options,
                |meta| {
                    let name = entry_name(meta);
                    let info = EntryInfo {
                        name: &name,
                        size: 0, // not in the callback; only used for progress
                        is_dir: meta.is_directory,
                    };
                    let mut progress = lock(&progress);
                    let plan = plan_entry(dest, &info, opts, &mut **progress)
                        .map_err(|e| park(&failure, e))?;
                    Ok(match plan {
                        // `rars` still decodes (and checks) skipped data:
                        // solid archives need it for what follows.
                        Plan::Skip | Plan::Directory => Box::new(io::sink()),
                        Plan::File(target) => {
                            let size = self.sizes.get(&meta.name).copied().unwrap_or(0);
                            progress.entry_started(&name, size);
                            let temp = TempPath::for_target(&target);
                            let file =
                                File::create(temp.path()).map_err(|e| park(&failure, e.into()))?;
                            Box::new(StagedFile {
                                out: Some(BufWriter::with_capacity(BUFFER_SIZE, file)),
                                temp: Some(temp),
                                opts: opts.clone(),
                                written: Arc::clone(&written),
                                failure: Arc::clone(&failure),
                            })
                        }
                    })
                },
                |meta, link| {
                    let what = if link.is_symlink() {
                        "symbolic links are"
                    } else {
                        "hard links and file copies are"
                    };
                    lock(&progress).warning(&format!(
                        "Skipped \"{}\": {what} not extracted.",
                        entry_name(meta)
                    ));
                    Ok(())
                },
            );

            done.store(true, Ordering::Release);
            watcher.thread().unpark();
            let _ = watcher.join();
            result
        });

        match result {
            Ok(()) => Ok(()),
            Err(e) => Err(match take(&failure) {
                Some(ours) => ours,
                None => convert(e, self.password.is_some(), self.next_part.as_deref()),
            }),
        }
    }
}

/// A file being unpacked into its `.unpacker-tmp`. `rars` flushes it exactly
/// once, after the last byte *and* the checksum check; that flush renames it
/// into place. Dropped without that flush (any error), the temp file goes.
struct StagedFile {
    out: Option<BufWriter<File>>,
    temp: Option<TempPath>,
    opts: Options,
    written: Arc<AtomicU64>,
    failure: Arc<Mutex<Option<Error>>>,
}

impl Write for StagedFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let out = self.out.as_mut().ok_or_else(already_closed)?;
        let n = out.write(buf)?;
        self.written.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        let Some(out) = self.out.take() else {
            return Ok(());
        };
        // Close before renaming: Windows refuses to rename a file that's open.
        out.into_inner().map_err(io::IntoInnerError::into_error)?;
        if let Some(temp) = self.temp.take() {
            temp.commit(&self.opts)
                .map_err(|e| park(&self.failure, e))?;
        }
        Ok(())
    }
}

fn already_closed() -> io::Error {
    io::Error::other("write after the file was finished")
}

/// Keeps our error for later and gives `rars` an I/O error to stop on.
fn park(slot: &Mutex<Option<Error>>, e: Error) -> io::Error {
    let message = e.to_string();
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    slot.get_or_insert(e);
    io::Error::other(message)
}

fn take(slot: &Mutex<Option<Error>>) -> Option<Error> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// The mutex guards no invariant, so a poisoned lock is still fine to use.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn entry_name(meta: &ExtractedEntryMeta) -> String {
    filename::decoded_name(&meta.name, meta.name_is_unicode, None)
        .map_or_else(|_| meta.name_lossy(), |n| lossy(&n))
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn missing_part(next_part: Option<&str>) -> Error {
    match next_part {
        Some(name) => Error::MissingVolume(name.to_owned()),
        None => Error::Corrupt("the archive continues in a part that is missing.".into()),
    }
}

/// Maps `rars` errors onto ours. `password_given`: we only pass a password
/// after the archive asked for one, so garbage after decrypting means the
/// password is wrong.
fn convert(e: rars::Error, password_given: bool, next_part: Option<&str>) -> Error {
    let text = e.root_cause().to_string();
    match e.kind() {
        ErrorKind::PasswordRequired => Error::PasswordRequired,
        ErrorKind::BadPassword => Error::WrongPassword,
        // RAR3 has no password check: a wrong one shows up as a bad CRC.
        ErrorKind::ChecksumMismatch if password_given => Error::WrongPassword,
        ErrorKind::Io => match e.root_cause() {
            rars::Error::Io(io) => {
                let os = io
                    .source()
                    .downcast_ref::<io::Error>()
                    .and_then(io::Error::raw_os_error);
                match os {
                    Some(code) => Error::Io(io::Error::from_raw_os_error(code)),
                    None if io.kind == io::ErrorKind::UnexpectedEof => Error::Corrupt(
                        "the archive ends too early; is a part missing or incomplete?".into(),
                    ),
                    None => Error::Io(io::Error::new(io.kind, text)),
                }
            }
            _ => Error::Io(io::Error::other(text)),
        },
        ErrorKind::UnsupportedFormat | ErrorKind::UnsupportedFeature => Error::Unsupported(text),
        ErrorKind::ResourceLimit => Error::Unsupported(format!(
            "this archive needs too much memory to unpack ({text})"
        )),
        _ => match e.root_cause() {
            rars::Error::MissingVolume => missing_part(next_part),
            _ if password_given && matches!(e.kind(), ErrorKind::InvalidArchive) => {
                Error::WrongPassword
            }
            _ => Error::Corrupt(text),
        },
    }
}

/// What `--repair` did to one part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartRepair {
    /// Damage found and fixed from the recovery record; the part was replaced.
    Repaired,
    /// The recovery record checked out: nothing was damaged.
    Intact,
    /// This part has no recovery record, so it was left as it is.
    NoRecord,
}

fn has_recovery_record(archive: &Archive) -> bool {
    match archive {
        Archive::Rar50Plus(a) => a.main.has_recovery_record(),
        Archive::Rar15To40(a) => a.main.has_recovery_record(),
        _ => false,
    }
}

/// Repairs every part of a RAR set from its recovery record, in place.
///
/// Each part is repaired into `<part>.unpacker-tmp` and only renamed over
/// the original once that worked, so a failed repair changes nothing.
/// Parts without a recovery record fail with a message saying so.
pub fn repair_set(set: &VolumeSet, password: Option<&str>) -> Result<Vec<(PathBuf, PartRepair)>> {
    if set.scheme == Scheme::Split {
        return Err(Error::Unsupported(
            "repairing a .rar.001 byte split; join the parts first".into(),
        ));
    }
    let given = password.is_some();
    let next_part = set.next_part_name();
    let mut done = Vec::new();
    for part in &set.parts {
        let options = ArchiveReadOptions::with_optional_password(password.map(str::as_bytes));
        let temp = TempPath::for_target(part);
        let report = match ReadSession::new(options).read_path(part) {
            Ok(archive) if !has_recovery_record(&archive) => {
                done.push((part.clone(), PartRepair::NoRecord));
                continue;
            }
            Ok(archive) => {
                let report = archive.repair_recovery_to_path_with_options(temp.path(), options);
                drop(archive); // close it: Windows can't replace an open file
                report
            }
            // Headers too damaged to read: RAR 5 can still repair straight
            // from the raw file, if its recovery record survived.
            Err(read_error) => File::open(part)
                .map_err(rars::Error::from)
                .and_then(|file| {
                    rars::rar50::repair_inline_recovery_to_path_with_options(
                        file,
                        temp.path(),
                        options,
                    )
                })
                .map_err(|_| read_error),
        }
        .map_err(|e| match convert(e, given, next_part.as_deref()) {
            Error::Corrupt(why) => Error::Corrupt(format!("{}: {why}", file_name(part))),
            other => other,
        })?;

        if report.changed {
            temp.commit(&Options::default())?;
            done.push((part.clone(), PartRepair::Repaired));
        } else {
            done.push((part.clone(), PartRepair::Intact));
        }
    }
    if done.iter().all(|(_, r)| *r == PartRepair::NoRecord) {
        return Err(Error::NoRecoveryRecord);
    }
    Ok(done)
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
