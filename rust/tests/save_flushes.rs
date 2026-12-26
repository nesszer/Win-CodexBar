//! Counts the file-system steps of one save by standing in for libc's `fsync` and
//! `rename` in this test binary. Each call still does its real work.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_int, c_long};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use codexbar_base::core::{RateWindow, record_provider_windows};
use codexbar_base::notifications::codex_reset_credit_expiry::ResetCreditReceiptStore;

const SYS_RENAME: c_long = 82;
const SYS_FSYNC: c_long = 74;

unsafe extern "C" {
    fn syscall(number: c_long, ...) -> c_long;
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// A file flush and how many bytes the file held then.
    FlushFile(u64),
    Publish(String),
    FlushFolder,
}

thread_local! {
    static STEPS: RefCell<Vec<Step>> = const { RefCell::new(Vec::new()) };
}

fn note(step: Step) {
    let _gone = STEPS.try_with(|steps| steps.borrow_mut().push(step));
}

// SAFETY: same signature and result as libc's fsync; it forwards to the kernel call.
#[unsafe(no_mangle)]
extern "C" fn fsync(fd: c_int) -> c_int {
    if let Ok(meta) = std::fs::metadata(format!("/proc/self/fd/{fd}")) {
        note(if meta.is_dir() {
            Step::FlushFolder
        } else {
            Step::FlushFile(meta.len())
        });
    }
    // SAFETY: fsync takes one descriptor and touches no memory.
    unsafe { syscall(SYS_FSYNC, fd) as c_int }
}

// SAFETY: same signature and result as libc's rename; it forwards to the kernel call.
#[unsafe(no_mangle)]
unsafe extern "C" fn rename(from: *const c_char, to: *const c_char) -> c_int {
    // SAFETY: rename's callers pass NUL-terminated paths.
    let target = unsafe { CStr::from_ptr(to) }.to_string_lossy().into_owned();
    note(Step::Publish(target));
    // SAFETY: both pointers come unchanged from the caller.
    unsafe { syscall(SYS_RENAME, from, to) as c_int }
}

fn steps_of(save: impl FnOnce()) -> Vec<Step> {
    STEPS.with(|steps| steps.borrow_mut().clear());
    save();
    STEPS.with(|steps| steps.borrow_mut().drain(..).collect())
}

fn assert_one_safe_publish(steps: &[Step], path: &Path) {
    let bytes = std::fs::metadata(path).unwrap().len();
    assert_eq!(
        steps,
        [
            Step::FlushFile(bytes),
            Step::Publish(path.to_string_lossy().into_owned()),
            Step::FlushFolder,
        ],
        "one flush of the whole file, one publish, one folder flush, in that order"
    );
}

fn only_file(folder: &Path) -> std::path::PathBuf {
    let names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(names.len(), 1, "no staged file stays behind: {names:?}");
    names[0].clone()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_save_flushes_and_publishes_the_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.json");
    for body in ["first", "a longer second body"] {
        for save in [
            codexbar_base::atomic_file::write_atomic,
            codexbar_base::atomic_file::write_atomic_private,
        ] {
            let steps = steps_of(|| save(&path, body.as_bytes()).unwrap());
            assert_one_safe_publish(&steps, &path);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
            assert_eq!(only_file(dir.path()), path);
        }
        assert_eq!(mode(&path), 0o600);
    }
}

#[test]
fn an_already_staged_file_is_still_flushed_before_it_is_published() {
    let dir = tempfile::tempdir().unwrap();
    let staged = dir.path().join("staged");
    let path = dir.path().join("saved.json");
    std::fs::write(&staged, "not flushed yet").unwrap();
    let steps = steps_of(|| codexbar_base::atomic_file::replace_staged(&staged, &path).unwrap());
    assert_one_safe_publish(&steps, &path);
}

/// Saves one receipt under `root` and returns the file it landed in.
fn receipts_file(root: &Path) -> std::path::PathBuf {
    ResetCreditReceiptStore::new(Some(root.to_path_buf())).commit(&["one".to_string()]);
    let mut path = root.to_path_buf();
    while path.is_dir() {
        path = only_file(&path);
    }
    path
}

#[test]
fn a_notification_store_publishes_once_and_keeps_its_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = receipts_file(dir.path());
    let mut store = ResetCreditReceiptStore::new(Some(dir.path().to_path_buf()));
    let steps = steps_of(|| store.commit(&["two".to_string()]));
    assert_one_safe_publish(&steps, &path);
    assert_eq!(only_file(path.parent().unwrap()), path);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{\n  \"version\": 1,\n  \"receipts\": [\n    \"one\",\n    \"two\"\n  ]\n}"
    );
}

fn record(provider: &str, minutes: i64) {
    let now = chrono::DateTime::from_timestamp(1_760_000_000, 0).unwrap()
        + chrono::Duration::minutes(minutes);
    let window = RateWindow::with_details(10.0, Some(300), Some(now), None);
    record_provider_windows(provider, Some("a@example.com"), &window, None, now);
}

/// The history store always writes under the user's config folder, so it gets its own.
fn config_folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: std guards its own environment access, and this binary has no C code
    // that reads the environment at the same time.
    unsafe { std::env::set_var("XDG_CONFIG_HOME", dir.path().canonicalize().unwrap()) };
    dir
}

#[test]
fn a_usage_history_publishes_once_and_keeps_every_sample() {
    let _folder = config_folder();
    let path = std::path::PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap())
        .join("CodexBar/history/flush-test-burndown-v1.json");
    record("flush-test", 0);
    let steps = steps_of(|| record("flush-test", 5));
    assert_one_safe_publish(&steps, &path);
    assert_eq!(mode(&path), 0o600);
    let staged: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.contains(".tmp-"))
        .collect();
    assert_eq!(staged, Vec::<String>::new());
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let account = saved["accounts"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(account[0]["entries"].as_array().unwrap().len(), 2);
}

/// Files can be renamed in a `0300` folder, but the folder itself cannot be opened.
#[test]
fn a_folder_that_cannot_be_opened_keeps_the_previous_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.json");
    std::fs::write(&path, "previous").unwrap();
    let folder_mode = |mode| {
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    folder_mode(0o300);
    let root = std::fs::File::open(dir.path()).is_ok();
    let saved = codexbar_base::atomic_file::write_atomic_private(&path, b"new");
    folder_mode(0o700);
    // Root opens any folder, so nothing fails there.
    assert_eq!(saved.is_ok(), root);
    let expected = if root { "new" } else { "previous" };
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
}

/// A folder in the way of the file makes the publish itself fail.
#[test]
fn a_failed_publish_leaves_no_staged_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = receipts_file(dir.path());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("keep"), "previous").unwrap();
    let mut store = ResetCreditReceiptStore::new(Some(dir.path().to_path_buf()));
    store.commit(&["two".to_string()]);
    assert_eq!(only_file(path.parent().unwrap()), path);
    assert_eq!(
        std::fs::read_to_string(path.join("keep")).unwrap(),
        "previous"
    );
}
