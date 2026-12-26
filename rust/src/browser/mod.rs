//! Browser detection and cookie extraction for Windows and WSL

pub mod choice;
pub(crate) mod claude_desktop;
pub mod cookie_cache;
mod cookie_host_index;
pub mod cookies;
pub mod detection;
pub mod leveldb;
pub mod session_scan;
pub mod storage_discovery;
pub mod wsl_paths;
