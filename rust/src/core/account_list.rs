//! Provider-declared account lists the Overview expands over.

/// A provider's account list, in the order the Overview prefers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountList {
    /// Managed Codex accounts.
    CodexManaged,
    /// The claude-swap or tcr account pool.
    ClaudeSwapPool,
    /// Saved Claude token accounts.
    ClaudeTokens,
}
