//! Native Windows process snapshot for the Stay Awake scan.
//!
//! The Agent Sessions list shells out to PowerShell (`Get-CimInstance
//! Win32_Process`), which is too heavy to run every 30 seconds. Stay Awake only
//! needs to know whether a live agent process exists, so it reads the
//! ToolHelp snapshot instead. Records go through the same classifier as the
//! CIM path; like that path, no command lines are collected.

use super::*;

impl LocalAgentSessionScanner {
    /// Whether at least one live local agent process (Codex, Claude, Pi/OMP)
    /// exists right now. Idle processes waiting for a prompt count. File-only
    /// rollouts and remote hosts are never consulted, so they cannot count.
    pub fn has_live_agent_process() -> Result<bool, String> {
        Ok(Self::holds_system_awake(&snapshot_processes()?))
    }

    /// Pure predicate behind [`Self::has_live_agent_process`].
    pub(super) fn holds_system_awake(processes: &[AgentProcessRecord]) -> bool {
        processes
            .iter()
            .any(|process| process.pid > 0 && process.is_agent())
    }
}

fn snapshot_processes() -> Result<Vec<AgentProcessRecord>, String> {
    Ok(crate::host::processes::snapshot()?
        .into_iter()
        .map(|entry| {
            WindowsProcessOutputParser::record(entry.pid, entry.ppid, None, Some(entry.name), None)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(pid: u32, name: &str) -> AgentProcessRecord {
        WindowsProcessOutputParser::record(pid, 1, None, Some(name.to_string()), None)
    }

    #[test]
    fn agent_processes_hold_the_system_awake() {
        for name in ["claude.exe", "codex.exe"] {
            let processes = [record(10, "explorer.exe"), record(11, name)];
            assert!(
                LocalAgentSessionScanner::holds_system_awake(&processes),
                "{name} should count"
            );
        }
    }

    #[test]
    fn helpers_and_unrelated_processes_do_not_hold_the_system_awake() {
        let processes = [
            record(10, "explorer.exe"),
            record(11, "Codex (Renderer)"),
            record(12, "codex app-server"),
            record(13, "node.exe"),
        ];
        assert!(!LocalAgentSessionScanner::holds_system_awake(&processes));
        assert!(!LocalAgentSessionScanner::holds_system_awake(&[]));
    }

    #[test]
    fn pid_zero_never_counts() {
        let processes = [record(0, "claude.exe")];
        assert!(!LocalAgentSessionScanner::holds_system_awake(&processes));
    }

    #[cfg(windows)]
    #[test]
    fn native_snapshot_lists_the_current_process() {
        let processes = snapshot_processes().expect("snapshot");
        assert!(processes.iter().any(|p| p.pid == std::process::id()));
    }
}
