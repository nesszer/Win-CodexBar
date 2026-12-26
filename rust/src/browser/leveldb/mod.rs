//! Read-only LevelDB reader for Chromium browser storage (Local Storage, and other LevelDB
//! directories a browser keeps under a profile).
//!
//! This is a small hand-written reader rather than a dependency: it understands the write-ahead
//! log and sorted-table formats, including Snappy-compressed table blocks, and resolves each user
//! key to its newest value by sequence number. It does not open the database, take its `LOCK`, or
//! write anything, so it can be pointed at a profile of a running browser.
//!
//! Known limits, all acceptable for a best-effort credential import:
//! - The `MANIFEST` is not consulted, so a table that compaction already obsoleted but the
//!   browser has not yet removed can still be read. Newer sequence numbers win, so this only
//!   matters for a deleted key whose tombstone was compacted away.
//! - Checksums are not verified and only the bytewise comparator is assumed (which is what
//!   `Local Storage` uses; a full scan does not depend on ordering anyway).
//! - Blocks using a compression type other than none/Snappy are skipped.
//! - Files larger than [`MAX_FILE_BYTES`], scans larger than [`MAX_TOTAL_SCAN_BYTES`], and blocks
//!   that decode beyond [`MAX_BLOCK_BYTES`] are skipped so a corrupt profile cannot exhaust
//!   memory or monopolize a refresh.
//!
//! [`read_current_value_strict`] is the stricter single-key variant for credentials whose stale
//! value must never be resurrected: it fails instead of skipping any file or block, and it
//! rejects symlinked entries and a directory that changes while it is read.

pub mod local_storage;
mod log;
pub mod snappy;
mod table;
mod varint;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::time::SystemTime;

/// Largest single log or table file that will be read into memory.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Largest total number of bytes scanned across a LevelDB directory.
pub const MAX_TOTAL_SCAN_BYTES: u64 = 256 * 1024 * 1024;
/// Largest decompressed table block accepted.
pub const MAX_BLOCK_BYTES: usize = 16 * 1024 * 1024;
/// Largest number of directory entries listed, database files or not.
pub const MAX_DIRECTORY_ENTRIES: usize = 8192;
const MAX_RECORDS_PER_DIRECTORY: usize = 250_000;
const MAX_LIVE_ENTRIES: usize = 100_000;
const MAX_LIVE_ENTRY_BYTES: usize = 64 * 1024 * 1024;

/// One live key/value pair of the database.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: Vec<u8>,
    pub value: Vec<u8>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Entry")
            .field("key", &"[REDACTED]")
            .field("value", &"[REDACTED]")
            .finish()
    }
}

/// Failure to read a LevelDB directory at all (per-file problems are skipped, not reported).
#[derive(Debug, thiserror::Error)]
pub enum LevelDbError {
    #[error("cannot read LevelDB directory: {0}")]
    Io(#[from] std::io::Error),
    #[error("LevelDB directory exceeds safe scan limits")]
    ResourceLimit,
    #[error("LevelDB directory could not be read completely and consistently")]
    Incomplete,
}

/// A put (`value: Some`) or delete (`value: None`) with the sequence number it was written at.
pub(crate) struct Record {
    pub(crate) key: Vec<u8>,
    pub(crate) sequence: u64,
    pub(crate) value: Option<Vec<u8>>,
}

#[derive(Default)]
struct EntryAccumulator<'a> {
    key_prefix: Option<&'a [u8]>,
    newest: BTreeMap<Vec<u8>, (u64, Option<Vec<u8>>)>,
    record_count: usize,
    retained_bytes: usize,
    resource_limit_exceeded: bool,
}

impl<'a> EntryAccumulator<'a> {
    fn absorb(&mut self, record: Record) -> bool {
        if self.record_count == MAX_RECORDS_PER_DIRECTORY {
            self.resource_limit_exceeded = true;
            return false;
        }
        self.record_count += 1;
        if self
            .key_prefix
            .is_some_and(|prefix| !record.key.starts_with(prefix))
        {
            return true;
        }

        let current_entry_count = self.newest.len();
        match self.newest.entry(record.key) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let existing = entry.get_mut();
                if existing.0 >= record.sequence {
                    return true;
                }
                let old_value_bytes = existing.1.as_ref().map_or(0, Vec::len);
                let new_value_bytes = record.value.as_ref().map_or(0, Vec::len);
                let next_retained_bytes = self
                    .retained_bytes
                    .checked_sub(old_value_bytes)
                    .and_then(|bytes| bytes.checked_add(new_value_bytes));
                let Some(next_retained_bytes) = next_retained_bytes else {
                    self.resource_limit_exceeded = true;
                    return false;
                };
                if next_retained_bytes > MAX_LIVE_ENTRY_BYTES {
                    self.resource_limit_exceeded = true;
                    return false;
                }
                self.retained_bytes = next_retained_bytes;
                *existing = (record.sequence, record.value);
                true
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                let Some(entry_bytes) = entry
                    .key()
                    .len()
                    .checked_add(record.value.as_ref().map_or(0, Vec::len))
                else {
                    self.resource_limit_exceeded = true;
                    return false;
                };
                let Some(next_retained_bytes) = self.retained_bytes.checked_add(entry_bytes) else {
                    self.resource_limit_exceeded = true;
                    return false;
                };
                if current_entry_count == MAX_LIVE_ENTRIES
                    || next_retained_bytes > MAX_LIVE_ENTRY_BYTES
                {
                    self.resource_limit_exceeded = true;
                    return false;
                }
                self.retained_bytes = next_retained_bytes;
                entry.insert((record.sequence, record.value));
                true
            }
        }
    }

    fn into_entries(self) -> Vec<Entry> {
        self.newest
            .into_iter()
            .filter_map(|(key, (_, value))| value.map(|value| Entry { key, value }))
            .collect()
    }
}

/// Read every live entry of the LevelDB directory `dir`, sorted by key.
///
/// Keys that were deleted (or whose newest record is a delete) are omitted. Unreadable or corrupt
/// files are skipped with a debug log; scans over the configured resource limits fail as a whole.
pub fn read_entries(dir: &Path) -> Result<Vec<Entry>, LevelDbError> {
    read_entries_with_budget(dir, MAX_TOTAL_SCAN_BYTES, None).map(|scan| scan.entries)
}

/// One finished read of a LevelDB directory.
pub(crate) struct DirectoryScan {
    pub(crate) entries: Vec<Entry>,
    pub(crate) scanned_bytes: u64,
    /// Every database file as it was when it was read, for [`files_unchanged`]. `None` when any
    /// file, block or record was skipped, or a file system does not tell replaced files apart.
    pub(crate) files: Option<Vec<FileStamp>>,
}

/// What tells a database file apart from a changed or replaced one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStamp {
    name: OsString,
    len: u64,
    modified: SystemTime,
    created: SystemTime,
    /// Differs when another file took this name. Windows can give that file the old creation time.
    identity: FileIdentity,
}

/// Volume and file number.
type FileIdentity = (u64, u64);

impl FileStamp {
    /// Taken from the open file: a Windows directory listing can show an old size for a file the
    /// browser still has open.
    fn of(path: &Path, file: &std::fs::File) -> Option<Self> {
        let metadata = file.metadata().ok()?;
        Self::new(
            path.file_name()?,
            metadata.len(),
            metadata.modified().ok(),
            metadata.created().ok(),
            file_identity(file),
        )
    }

    fn new(
        name: &OsStr,
        len: u64,
        modified: Option<SystemTime>,
        created: Option<SystemTime>,
        identity: Option<FileIdentity>,
    ) -> Option<Self> {
        Some(Self {
            name: name.to_os_string(),
            len,
            modified: modified?,
            created: created?,
            identity: identity?,
        })
    }
}

#[cfg(windows)]
fn file_identity(file: &std::fs::File) -> Option<FileIdentity> {
    use std::os::windows::io::AsRawHandle;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` is an open file handle and `info` is valid for writes for the duration of
    // the call.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((u64::from(info.dwVolumeSerialNumber), index))
}

#[cfg(unix)]
fn file_identity(file: &std::fs::File) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt;

    let metadata = file.metadata().ok()?;
    Some((metadata.dev(), metadata.ino()))
}

#[cfg(not(any(windows, unix)))]
fn file_identity(_file: &std::fs::File) -> Option<FileIdentity> {
    None
}

/// Whether the database files of `dir` are still exactly `files` and can all be opened.
///
/// Names are compared before any file is opened, and the first difference ends the check, so a
/// new file is left to the reader and its limits.
pub fn files_unchanged(dir: &Path, files: &[FileStamp]) -> bool {
    let Ok(listing) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut paths = Vec::new();
    for (count, dir_entry) in listing.enumerate() {
        let Ok(dir_entry) = dir_entry else {
            return false;
        };
        if count == MAX_DIRECTORY_ENTRIES {
            return false;
        }
        let path = dir_entry.path();
        if FileKind::of(&path).is_some() {
            paths.push(path);
        }
    }
    if paths.len() != files.len() {
        return false;
    }
    let by_name: BTreeMap<&OsStr, &FileStamp> = files
        .iter()
        .map(|file| (file.name.as_os_str(), file))
        .collect();
    let Some(expected) = paths
        .iter()
        .map(|path| by_name.get(path.file_name()?).copied())
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    paths.iter().zip(expected).all(|(path, expected)| {
        std::fs::File::open(path)
            .ok()
            .and_then(|file| FileStamp::of(path, &file))
            .is_some_and(|found| found == *expected)
    })
}

pub(crate) fn read_entries_with_budget(
    dir: &Path,
    max_total_bytes: u64,
    key_prefix: Option<&[u8]>,
) -> Result<DirectoryScan, LevelDbError> {
    let mut entries = EntryAccumulator {
        key_prefix,
        ..EntryAccumulator::default()
    };
    let mut scanned_bytes = 0u64;
    let mut files = Some(Vec::new());

    for (directory_entry_count, dir_entry) in std::fs::read_dir(dir)?.enumerate() {
        if directory_entry_count == MAX_DIRECTORY_ENTRIES {
            return Err(LevelDbError::ResourceLimit);
        }
        let Ok(dir_entry) = dir_entry else {
            files = None;
            continue;
        };
        let path = dir_entry.path();
        let Some(kind) = FileKind::of(&path) else {
            continue;
        };
        let remaining_bytes = max_total_bytes.saturating_sub(scanned_bytes);
        let read = std::fs::File::open(&path)
            .map_err(BoundedReadError::Io)
            .and_then(|file| {
                // Taken before the read: a write during it makes the next stamp differ.
                let stamp = FileStamp::of(&path, &file);
                files = files.take().zip(stamp).map(|(mut files, stamp)| {
                    files.push(stamp);
                    files
                });
                read_bounded_open_file(file, remaining_bytes)
            });
        let data = match read {
            Ok(data) => data,
            Err(BoundedReadError::FileTooLarge) => {
                files = None;
                continue;
            }
            Err(BoundedReadError::BudgetExceeded) => return Err(LevelDbError::ResourceLimit),
            Err(BoundedReadError::Io(error)) => {
                tracing::debug!(file = ?path.file_name(), %error, "skipping unreadable LevelDB file");
                files = None;
                continue;
            }
        };
        let file_bytes = u64::try_from(data.len()).map_err(|_| LevelDbError::ResourceLimit)?;
        scanned_bytes = scanned_bytes
            .checked_add(file_bytes)
            .ok_or(LevelDbError::ResourceLimit)?;
        let complete = match kind {
            FileKind::Log => log::read_log_until(&data, &mut |record| entries.absorb(record)),
            FileKind::Table => {
                match table::read_table_until(&data, &mut |record| entries.absorb(record)) {
                    Ok((0, finished)) => finished,
                    Ok((skipped, _)) => {
                        tracing::debug!(
                            file = ?path.file_name(),
                            skipped,
                            "skipped undecodable LevelDB table blocks"
                        );
                        false
                    }
                    Err(error) => {
                        tracing::debug!(file = ?path.file_name(), %error, "skipping malformed LevelDB table");
                        false
                    }
                }
            }
        };
        if !complete {
            files = None;
        }
        if entries.resource_limit_exceeded {
            return Err(LevelDbError::ResourceLimit);
        }
    }

    Ok(DirectoryScan {
        entries: entries.into_entries(),
        scanned_bytes,
        files,
    })
}

/// Newest live value of exactly `key` in the LevelDB directory `dir`, or `None` when the key is
/// absent or its newest record is a delete.
///
/// A skipped file or block could hold a newer record or tombstone for `key`, so unlike
/// [`read_entries`] every problem fails the whole read with [`LevelDbError::Incomplete`]: a
/// missing `CURRENT`, a symlinked entry, an oversized or unreadable file, a malformed table or
/// data block, a torn log record, or a directory listing whose names, sizes or modification
/// times differ after the read. The `MANIFEST` is still not consulted and checksums are not
/// verified, so this narrows rather than eliminates the window for a concurrent writer.
pub fn read_current_value_strict(dir: &Path, key: &[u8]) -> Result<Option<Vec<u8>>, LevelDbError> {
    let before = directory_fingerprint(dir)?;
    if !before.iter().any(|file| file.name == "CURRENT") {
        return Err(LevelDbError::Incomplete);
    }
    let mut entries = EntryAccumulator {
        key_prefix: Some(key),
        ..EntryAccumulator::default()
    };
    let mut scanned_bytes = 0u64;
    for file in &before {
        let path = dir.join(&file.name);
        let Some(kind) = FileKind::of(&path) else {
            continue;
        };
        let remaining_bytes = MAX_TOTAL_SCAN_BYTES.saturating_sub(scanned_bytes);
        let data = match open_no_follow(&path)
            .map_err(BoundedReadError::Io)
            .and_then(|file| read_bounded_open_file(file, remaining_bytes))
        {
            Ok(data) => data,
            Err(BoundedReadError::BudgetExceeded) => return Err(LevelDbError::ResourceLimit),
            Err(BoundedReadError::FileTooLarge | BoundedReadError::Io(_)) => {
                return Err(LevelDbError::Incomplete);
            }
        };
        let file_bytes = u64::try_from(data.len()).map_err(|_| LevelDbError::ResourceLimit)?;
        scanned_bytes = scanned_bytes
            .checked_add(file_bytes)
            .ok_or(LevelDbError::ResourceLimit)?;
        let complete = match kind {
            FileKind::Log => log::read_log_until(&data, &mut |record| entries.absorb(record)),
            FileKind::Table => matches!(
                table::read_table_until(&data, &mut |record| entries.absorb(record)),
                Ok((0, true))
            ),
        };
        if entries.resource_limit_exceeded {
            return Err(LevelDbError::ResourceLimit);
        }
        if !complete {
            return Err(LevelDbError::Incomplete);
        }
    }
    if directory_fingerprint(dir)? != before {
        return Err(LevelDbError::Incomplete);
    }
    Ok(entries.newest.remove(key).and_then(|(_, value)| value))
}

#[derive(PartialEq, Eq)]
struct FileFingerprint {
    name: std::ffi::OsString,
    len: u64,
    modified: Option<std::time::SystemTime>,
}

fn directory_fingerprint(dir: &Path) -> Result<Vec<FileFingerprint>, LevelDbError> {
    let mut files = Vec::new();
    for (count, dir_entry) in std::fs::read_dir(dir)?.enumerate() {
        if count == MAX_DIRECTORY_ENTRIES {
            return Err(LevelDbError::ResourceLimit);
        }
        let dir_entry = dir_entry.map_err(|_| LevelDbError::Incomplete)?;
        // `DirEntry::metadata` does not traverse links; junctions count as symlinks on Windows.
        let metadata = dir_entry.metadata().map_err(|_| LevelDbError::Incomplete)?;
        if metadata.file_type().is_symlink() {
            return Err(LevelDbError::Incomplete);
        }
        files.push(FileFingerprint {
            name: dir_entry.file_name(),
            len: metadata.len(),
            modified: metadata.modified().ok(),
        });
    }
    files.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(files)
}

/// Open `path` for reading without following a link swapped in after the directory listing.
fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

#[derive(Clone, Copy)]
enum FileKind {
    Log,
    Table,
}

impl FileKind {
    fn of(path: &Path) -> Option<Self> {
        let extension = path.extension().and_then(OsStr::to_str)?;
        if extension.eq_ignore_ascii_case("log") {
            Some(Self::Log)
        } else if extension.eq_ignore_ascii_case("ldb") || extension.eq_ignore_ascii_case("sst") {
            Some(Self::Table)
        } else {
            None
        }
    }
}

enum BoundedReadError {
    Io(std::io::Error),
    FileTooLarge,
    BudgetExceeded,
}

fn read_bounded_open_file(
    file: std::fs::File,
    remaining_bytes: u64,
) -> Result<Vec<u8>, BoundedReadError> {
    let size = file.metadata().map_err(BoundedReadError::Io)?.len();
    if size > MAX_FILE_BYTES {
        return Err(BoundedReadError::FileTooLarge);
    }
    if size > remaining_bytes {
        return Err(BoundedReadError::BudgetExceeded);
    }

    let read_limit = MAX_FILE_BYTES.min(remaining_bytes);
    let reserve = usize::try_from(size).map_err(|_| BoundedReadError::FileTooLarge)?;
    let mut data = Vec::new();
    data.try_reserve_exact(reserve)
        .map_err(|error| BoundedReadError::Io(std::io::Error::other(error)))?;
    file.take(read_limit + 1)
        .read_to_end(&mut data)
        .map_err(BoundedReadError::Io)?;
    let data_len = u64::try_from(data.len()).map_err(|_| BoundedReadError::FileTooLarge)?;
    if data_len > MAX_FILE_BYTES {
        return Err(BoundedReadError::FileTooLarge);
    }
    if data_len > remaining_bytes {
        return Err(BoundedReadError::BudgetExceeded);
    }
    Ok(data)
}
