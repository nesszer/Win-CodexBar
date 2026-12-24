//! Disk cache for the Muse local token history scan.

use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileStamp {
    pub identity: String,
    pub length: u64,
    pub modified_ms: u128,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedFile {
    pub stamp: Option<FileStamp>,
    pub events: Vec<Event>,
    pub complete: bool,
    pub digest: String,
    /// A `None` bound means no recognized events were dropped on that side.
    pub since_day: Option<String>,
    pub until_day: Option<String>,
}
impl CachedFile {
    pub fn covers(&self, since: &str, until: &str) -> bool {
        if let Some(since_day) = &self.since_day
            && since < since_day.as_str()
        {
            return false;
        }
        if let Some(until_day) = &self.until_day
            && until > until_day.as_str()
        {
            return false;
        }
        true
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Cache {
    pub version: u32,
    pub sessions_root: String,
    #[serde(default)]
    pub line_byte_limit: Option<usize>,
    pub timezone: String,
    pub files: BTreeMap<String, CachedFile>,
}
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(FileStamp {
        identity: platform_file_identity(path, &metadata)?,
        length: metadata.len(),
        modified_ms: metadata
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis(),
    })
}
#[cfg(windows)]
pub fn platform_file_identity(path: &Path, _metadata: &fs::Metadata) -> Option<String> {
    use std::os::windows::io::AsRawHandle;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let file = File::open(path).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The file handle is open for the duration of this call and the
    // output structure is valid for writes.
    let ok = unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) };
    if ok.is_err() {
        return None;
    }
    let file_index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
    Some(format!("{}:{file_index}", info.dwVolumeSerialNumber))
}
#[cfg(unix)]
pub fn platform_file_identity(_path: &Path, metadata: &fs::Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt;

    Some(format!("{}:{}", metadata.dev(), metadata.ino()))
}
#[cfg(not(any(unix, windows)))]
pub fn platform_file_identity(_path: &Path, metadata: &fs::Metadata) -> Option<String> {
    metadata
        .created()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_nanos().to_string())
}
pub fn digest_bytes(path: &Path, stamp: &FileStamp, state: &mut ScanState) -> Option<String> {
    if !state.charge_file(stamp.length) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut bytes_read = 0_u64;
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        bytes_read = bytes_read.checked_add(u64::try_from(read).ok()?)?;
        if state.check() {
            return None;
        }
    }
    if bytes_read != stamp.length || file_stamp(path).as_ref() != Some(stamp) {
        return None;
    }
    Some(format!("{:x}", hasher.finalize()))
}
pub fn cache_path(root: &Path) -> PathBuf {
    root.join("cost-usage").join(CACHE_FILE)
}
pub fn load_cache(root: &Path, sessions: &Path) -> Cache {
    let path = cache_path(root);
    let Ok(metadata) = fs::metadata(&path) else {
        return Cache::default();
    };
    if metadata.len() > MAX_CACHE_BYTES {
        return Cache::default();
    }
    let Ok(bytes) = fs::read(&path) else {
        return Cache::default();
    };
    let Ok(cache) = serde_json::from_slice::<Cache>(&bytes) else {
        return Cache::default();
    };
    if cache.version == CACHE_VERSION
        && cache.sessions_root == sessions.to_string_lossy()
        && cache.timezone == crate::cost_reporting_period::cost_bucket_zone().identifier()
    {
        cache
    } else {
        Cache::default()
    }
}
pub fn save_cache(root: &Path, sessions: &Path, mut cache: Cache) {
    cache.version = CACHE_VERSION;
    cache.sessions_root = sessions.to_string_lossy().into_owned();
    cache.timezone = crate::cost_reporting_period::cost_bucket_zone().identifier();
    let Ok(bytes) = serde_json::to_vec(&cache) else {
        return;
    };
    if bytes.len() as u64 > MAX_CACHE_BYTES {
        return;
    }
    let path = cache_path(root);
    let Some(parent) = path.parent() else { return };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    if let Err(error) = crate::atomic_file::write_atomic(&path, &bytes) {
        tracing::debug!(?error, "failed to write Muse usage cache");
    }
}
