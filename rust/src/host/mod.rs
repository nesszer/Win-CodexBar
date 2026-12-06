//! Host module for process management and command execution

pub mod clipboard;
pub mod command_runner;
pub mod console_launch;
pub mod helper_lookup;
pub mod processes;
pub mod session;

// Re-exports for future CLI integration
#[allow(
    unused_imports,
    reason = "command runner API re-exported for future CLI integration"
)]
pub use command_runner::{CommandError, CommandOptions, CommandResult, CommandRunner};
