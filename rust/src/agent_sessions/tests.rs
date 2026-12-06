#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use chrono::TimeZone;
    use std::fs;
    use std::io;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn process_parser_filters_helpers_app_server_duplicates_and_malformed_lines() {
        let output = "\
101   1 Mon Jul  6 09:00:00 2026 /Applications/Claude.app/Contents/Resources/disclaimer /Users/test/Library/Application Support/Claude/claude-code/claude --dangerously-skip-permissions
102 101 Mon Jul  6 09:00:01 2026 /Users/test/Library/Application Support/Claude/claude-code/claude --dangerously-skip-permissions
102 101 Mon Jul  6 09:00:01 2026 /Users/test/Library/Application Support/Claude/claude-code/claude --dangerously-skip-permissions
201   1 Mon Jul  6 09:01:00 2026 /opt/homebrew/bin/codex exec --full-auto strange argv here
202   1 Mon Jul  6 09:02:00 2026 /Applications/Codex.app/Contents/Resources/codex app-server --listen stdio
203   1 Mon Jul  6 09:03:00 2026 /usr/local/bin/codex --help
301   1 Mon Jul  6 09:04:00 2026 /Users/test/.local/bin/claude-code-acp --stdio
401   1 Mon Jul  6 09:05:00 2026 /Applications/Codex.app/Contents/Frameworks/Codex Framework.framework/Helpers/Codex (Renderer) --type=renderer
bad line
";

        let records = AgentPSOutputParser::parse(output);
        let agents = AgentPSOutputParser::agent_processes(&records);

        assert_eq!(agents.len(), 2);
    }

    #[test]
    fn session_scan_config_cuts_off_active_and_file_only_windows() {
        let config = SessionScanConfig::default();
        let now = Utc.with_ymd_and_hms(2026, 7, 12, 0, 0, 0).unwrap();

        assert_eq!(
            config.state(Some(now - chrono::Duration::seconds(119)), now, true),
            AgentSessionState::Active
        );
        assert_eq!(
            config.state(Some(now - chrono::Duration::seconds(121)), now, true),
            AgentSessionState::Idle
        );
        assert!(config.file_only_session_allowed(now - chrono::Duration::minutes(29), now));
        assert!(!config.file_only_session_allowed(now - chrono::Duration::minutes(31), now));
    }

    #[test]
    fn agent_session_round_trips_json() {
        let session = AgentSession {
            id: "session-1".to_string(),
            provider: AgentSessionProvider::Codex,
            dialect: None,
            session_name: None,
            source: AgentSessionSource::DesktopApp,
            state: AgentSessionState::Active,
            pid: Some(1234),
            transcript_path: Some("C:\\sessions\\rollout.jsonl".to_string()),
            host: "devbox".to_string(),
            workspace: AgentSessionWorkspace {
                cwd: Some("C:\\work\\proj".to_string()),
                project_name: Some("proj".to_string()),
            },
            activity: AgentSessionActivity {
                started_at: Some(Utc.with_ymd_and_hms(2026, 7, 12, 0, 0, 0).unwrap()),
                last_activity_at: Some(Utc.with_ymd_and_hms(2026, 7, 12, 0, 1, 0).unwrap()),
            },
            focus_target: AgentSessionFocusTarget::Process { pid: 1234 },
        };

        let json = serde_json::to_string(&session).unwrap();
        let round_tripped: AgentSession = serde_json::from_str(&json).unwrap();
        assert_eq!(round_tripped, session);
        assert!(json.contains("\"focusTarget\""));
    }

    #[test]
    fn focus_result_serializes_safely() {
        let focused = serde_json::to_value(&SessionFocusResult::Focused).unwrap();
        let unsupported = serde_json::to_value(&SessionFocusResult::Unsupported {
            message: "focus unavailable".to_string(),
        })
        .unwrap();
        let failed = serde_json::to_value(&SessionFocusResult::Failed {
            message: "failed to focus".to_string(),
        })
        .unwrap();

        assert!(focused.is_string() || focused.is_object());
        assert_eq!(unsupported["message"], "focus unavailable");
        assert_eq!(failed["message"], "failed to focus");
    }

    #[test]
    fn host_validation_dedupes_and_rejects_unsafe_values() {
        let hosts = RemoteSessionFetcher::sanitized_hosts(&[
            "".to_string(),
            " ".to_string(),
            "-bad".to_string(),
            "good".to_string(),
            "good".to_string(),
            "GOOD".to_string(),
            "bad host".to_string(),
            "bad\tcontrol".to_string(),
        ]);
        assert_eq!(hosts, vec!["good".to_string()]);
    }

    #[test]
    fn ssh_username_case_is_preserved_while_host_case_dedupes() {
        let hosts = RemoteSessionFetcher::sanitized_hosts(&[
            "Alice@HOST".to_string(),
            "Alice@host".to_string(),
            "alice@host".to_string(),
            "alice@HOST".to_string(),
            "HOST".to_string(),
            "host".to_string(),
        ]);

        assert_eq!(
            hosts,
            vec![
                "Alice@HOST".to_string(),
                "alice@host".to_string(),
                "HOST".to_string()
            ]
        );
        assert_eq!(
        RemoteSessionFetcher::merge_hosts(
            &["Alice@HOST".to_string()],
            &["alice@host".to_string()]
        ),
        vec!["Alice@HOST".to_string(), "alice@host".to_string()]
    );
}

    #[test]
    fn tailscale_parser_returns_online_peer_dns_names() {
        let json = r#"{
            "Self": {"DNSName": "this-pc.tailnet.ts.net."},
            "Peer": {
                "one": {"DNSName": "devbox.tailnet.ts.net.", "Online": true},
                "two": {"DNSName": "offline.tailnet.ts.net.", "Online": false},
                "three": {"DNSName": "", "Online": true}
            }
        }"#;

        assert_eq!(
            TailscaleStatusParser::hosts(json).unwrap(),
            vec!["devbox.tailnet.ts.net"]
        );
    }

    #[test]
    fn tailscale_parser_rejects_malformed_json() {
        assert!(TailscaleStatusParser::hosts("{").is_err());
    }

    #[test]
    fn automatic_and_manual_hosts_are_validated_and_deduplicated() {
        assert_eq!(
            RemoteSessionFetcher::merge_hosts(
                &["manual".into(), "DEVBOX.tailnet.ts.net".into()],
                &["devbox.tailnet.ts.net".into(), "-unsafe".into()],
            ),
            vec!["manual", "DEVBOX.tailnet.ts.net"]
        );
    }

    #[test]
    fn codex_rollout_parser_reads_first_line_metadata() {
        let metadata = CodexRolloutFirstLineParser::parse(
            r#"{"type":"session_meta","payload":{"session_id":"abc","cwd":"C:\\work\\proj","originator":"codex_exec","source":"cli"}}"#,
        )
        .unwrap();
        assert_eq!(metadata.session_id, "abc");
        assert_eq!(metadata.cwd.as_deref(), Some("C:\\work\\proj"));
    }

    #[test]
    fn claude_cwd_escape_is_stable() {
        assert_eq!(
            ClaudeSessionProjectMapper::escaped_cwd(r"C:\Users\me\My Project!"),
            "C--Users-me-My-Project-"
        );
    }

    #[test]
    fn remote_session_result_round_trips() {
        let result = AgentSessionHostResult {
            host: "devbox".to_string(),
            sessions: vec![AgentSession {
                id: "session-1".to_string(),
                provider: AgentSessionProvider::Claude,
                dialect: None,
                session_name: None,
                source: AgentSessionSource::Cli,
                state: AgentSessionState::Idle,
                pid: None,
                transcript_path: None,
                host: "devbox".to_string(),
                workspace: AgentSessionWorkspace {
                    cwd: None,
                    project_name: None,
                },
                activity: AgentSessionActivity {
                    started_at: None,
                    last_activity_at: None,
                },
                focus_target: AgentSessionFocusTarget::None,
            }],
            error: Some("ssh not found".to_string()),
        };

        let json = serde_json::to_string(&result).unwrap();
        let decoded: AgentSessionHostResult = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, result);
    }

    #[cfg(windows)]
    #[test]
    fn native_record_for_a_renamed_agent_process_classifies_as_agent() {
        use crate::host::processes;

        let child = processes::test_support::RenamedPing::spawn();
        let entry = processes::snapshot()
            .expect("process snapshot")
            .into_iter()
            .find(|entry| entry.pid == child.pid())
            .expect("child is in the snapshot");
        let record = WindowsProcessOutputParser::record(
            entry.pid,
            entry.ppid,
            processes::start_time(entry.pid),
            Some(entry.name),
            processes::image_path(entry.pid).as_deref(),
        );

        assert!(record.is_agent(), "{record:?}");
        assert_eq!(record.provider, Some(AgentSessionProvider::Codex));
        assert!(record.command.is_none());
    }

    #[test]
    fn codex_discovery_only_builds_today_and_yesterday_directories() {
        let now = Utc.with_ymd_and_hms(2026, 7, 12, 1, 2, 3).unwrap();
        let root = Path::new(r"C:\Users\me\.codex\sessions");

        let directories = LocalAgentSessionScanner::codex_day_directories(root, now.date_naive());

        assert_eq!(
            directories,
            vec![
                root.join("2026").join("07").join("12"),
                root.join("2026").join("07").join("11"),
            ]
        );
    }

    #[test]
    fn claude_metadata_parser_stops_after_session_and_cwd_are_known() {
        struct FirstLineOnly {
            bytes: &'static [u8],
            offset: usize,
        }

        impl Read for FirstLineOnly {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                assert!(
                    self.offset < self.bytes.len(),
                    "parser read past complete metadata"
                );
                buffer[0] = self.bytes[self.offset];
                self.offset += 1;
                Ok(1)
            }
        }

        let input = FirstLineOnly {
            bytes:
                b"{\"type\":\"user\",\"sessionId\":\"session-1\",\"cwd\":\"C:\\\\work\\\\proj\"}\n",
            offset: 0,
        };

        let metadata = ClaudeTranscriptMetadataParser::parse(input).unwrap();

        assert_eq!(metadata.session_id.as_deref(), Some("session-1"));
        assert_eq!(metadata.cwd.as_deref(), Some(r"C:\work\proj"));
    }

    #[test]
    fn claude_transcript_discovery_preserves_legacy_order_and_metadata() {
        let root = tempfile::tempdir().expect("tempdir");
        let older = root.path().join("older");
        let newer = root.path().join("newer");
        fs::create_dir_all(&older).expect("older project");
        fs::create_dir_all(&newer).expect("newer project");
        let older_file = older.join("older.jsonl");
        let newer_file = newer.join("newer.jsonl");
        fs::write(
            &older_file,
            r#"{"type":"user","sessionId":"older-session","cwd":"C:\\work\\older"}
"#,
        )
        .expect("older transcript");
        fs::write(
            &newer_file,
            r#"{"type":"user","sessionId":"newer-session","cwd":"C:\\work\\newer"}
"#,
        )
        .expect("newer transcript");

        let older_time = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
        let newer_time = std::time::SystemTime::now();
        fs::File::options()
            .write(true)
            .open(&older_file)
            .expect("older handle")
            .set_modified(older_time)
            .expect("older mtime");
        fs::File::options()
            .write(true)
            .open(&newer_file)
            .expect("newer handle")
            .set_modified(newer_time)
            .expect("newer mtime");

        let mut budget = pi_family::DirectoryScanBudget::new(512, 1, Duration::from_secs(5));
        let transcripts = LocalAgentSessionScanner::claude_transcripts_from_roots(
            &[root.path().to_path_buf()],
            Vec::new(),
            2,
            &mut budget,
        );

        assert_eq!(
            transcripts
                .iter()
                .map(|transcript| transcript.metadata.session_id.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("newer-session"), Some("older-session")]
        );
        assert_eq!(
            transcripts
                .iter()
                .map(|transcript| transcript.metadata.cwd.as_deref())
                .collect::<Vec<_>>(),
            vec![Some(r"C:\work\newer"), Some(r"C:\work\older")]
        );
    }

    #[test]
    fn budgeted_claude_mapper_preserves_legacy_output() {
        let home = tempfile::tempdir().expect("home");
        let cwd = r"C:\work\project";
        let project = home
            .path()
            .join(".claude")
            .join("projects")
            .join(ClaudeSessionProjectMapper::escaped_cwd(cwd));
        fs::create_dir_all(&project).expect("project");
        let older = project.join("older.jsonl");
        let newer = project.join("newer.jsonl");
        fs::write(&older, b"older").expect("older");
        fs::write(&newer, b"newer").expect("newer");
        fs::File::options()
            .write(true)
            .open(&older)
            .expect("older handle")
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(5))
            .expect("older mtime");

        let legacy = ClaudeSessionProjectMapper::transcripts(cwd, home.path());
        let mut budget = pi_family::DirectoryScanBudget::new_with_deadline_for_test(
            512,
            1,
            Instant::now() + Duration::from_secs(30),
        );
        let budgeted = ClaudeSessionProjectMapper::transcripts_with_budget(
            cwd,
            home.path(),
            &mut budget,
        );

        assert_eq!(budgeted, legacy);
    }

    #[test]
    fn claude_transcript_enrichment_does_not_start_after_deadline() {
        let root = tempfile::tempdir().expect("tempdir");
        let project = root.path().join("project");
        fs::create_dir_all(&project).expect("project");
        fs::write(
            project.join("session.jsonl"),
            r#"{"type":"user","sessionId":"session-1","cwd":"C:\\work\\proj"}
"#,
        )
        .expect("transcript");
        let mut budget = pi_family::DirectoryScanBudget::new_with_deadline_for_test(
            512,
            1,
            Instant::now(),
        );

        let transcripts = LocalAgentSessionScanner::claude_transcripts_from_roots(
            &[root.path().to_path_buf()],
            Vec::new(),
            1,
            &mut budget,
        );

        assert!(transcripts.is_empty());
    }

    #[test]
    fn claude_desktop_root_discovery_honors_shared_deadline() {
        let app_data = tempfile::tempdir().expect("tempdir");
        let projects = app_data
            .path()
            .join("claude-code-sessions")
            .join("account")
            .join("workspace")
            .join(".claude")
            .join("projects");
        fs::create_dir_all(&projects).expect("desktop projects");

        let mut live_budget = pi_family::DirectoryScanBudget::new(512, 4, Duration::from_secs(5));
        let roots = claude_desktop::ClaudeDesktopProjectsLocator::roots_under(
            app_data.path(),
            &mut live_budget,
        );
        assert_eq!(roots, vec![pi_family::canonicalize_for_scan(&projects)]);

        let mut expired_budget = pi_family::DirectoryScanBudget::new_with_deadline_for_test(
            512,
            4,
            Instant::now(),
        );
        let expired = claude_desktop::ClaudeDesktopProjectsLocator::roots_under(
            app_data.path(),
            &mut expired_budget,
        );
        assert!(expired.is_empty());
    }

    #[test]
    fn claude_desktop_cost_discovery_admits_cowork_audit_files_only_for_cost() {
        let app_data = tempfile::tempdir().expect("tempdir");
        let session = app_data
            .path()
            .join("local-agent-mode-sessions")
            .join("account")
            .join("workspace")
            .join("session");
        fs::create_dir_all(&session).expect("session dir");
        let audit = session.join("audit.jsonl");
        fs::write(&audit, "{}\n").expect("audit file");
        let projects = app_data
            .path()
            .join("claude-code-sessions")
            .join("account")
            .join(".claude")
            .join("projects");
        fs::create_dir_all(&projects).expect("desktop projects");
        let roots_input = [app_data.path().to_path_buf()];

        let mut budget = pi_family::DirectoryScanBudget::new(512, 4, Duration::from_secs(5));
        let cost = claude_desktop::ClaudeDesktopProjectsLocator::cost_roots_under(
            &roots_input,
            &mut budget,
        );
        let mut expected = vec![
            pi_family::canonicalize_for_scan(&audit),
            pi_family::canonicalize_for_scan(&projects),
        ];
        expected.sort();
        assert_eq!(
            cost,
            claude_desktop::ClaudeDesktopCostRoots {
                paths: expected,
                complete: true,
            }
        );

        // Live-session discovery keeps its project-only output.
        let mut live_budget = pi_family::DirectoryScanBudget::new(512, 4, Duration::from_secs(5));
        let live = claude_desktop::ClaudeDesktopProjectsLocator::roots_under(
            app_data.path(),
            &mut live_budget,
        );
        assert_eq!(live, vec![pi_family::canonicalize_for_scan(&projects)]);

        // An expired clock and an exhausted entry cap both report incomplete.
        let mut expired_budget = pi_family::DirectoryScanBudget::new_with_deadline_for_test(
            512,
            4,
            Instant::now(),
        );
        let expired = claude_desktop::ClaudeDesktopProjectsLocator::cost_roots_under(
            &roots_input,
            &mut expired_budget,
        );
        assert!(expired.paths.is_empty());
        assert!(!expired.complete);

        let mut capped_budget = pi_family::DirectoryScanBudget::new(1, 4, Duration::from_secs(5));
        let capped = claude_desktop::ClaudeDesktopProjectsLocator::cost_roots_under(
            &roots_input,
            &mut capped_budget,
        );
        assert!(!capped.complete);
    }

    #[test]
    fn focus_rejects_remote_and_file_only_targets_explicitly() {
        let remote = AgentSession {
            id: "remote".to_string(),
            provider: AgentSessionProvider::Codex,
            dialect: None,
            session_name: None,
            source: AgentSessionSource::Cli,
            state: AgentSessionState::Active,
            pid: Some(42),
            transcript_path: None,
            host: "other-host".to_string(),
            workspace: AgentSessionWorkspace {
                cwd: None,
                project_name: None,
            },
            activity: AgentSessionActivity {
                started_at: None,
                last_activity_at: None,
            },
            focus_target: AgentSessionFocusTarget::Process { pid: 42 },
        };
        let file_only = AgentSession {
            host: "localhost".to_string(),
            focus_target: AgentSessionFocusTarget::Transcript {
                transcript_path: "session.jsonl".to_string(),
            },
            ..remote.clone()
        };

        assert!(matches!(
            focus_session(&remote),
            SessionFocusResult::Unsupported { .. }
        ));
        assert!(matches!(
            focus_session(&file_only),
            SessionFocusResult::Unsupported { .. }
        ));
        assert!(matches!(
            request_session_attention(&remote),
            Err(SessionFocusResult::Unsupported { .. })
        ));
        assert!(matches!(
            request_session_attention(&file_only),
            Err(SessionFocusResult::Unsupported { .. })
        ));
    }

    #[test]
    fn ssh_fetch_uses_noninteractive_options_and_a_strict_timeout() {
        let options =
            RemoteSessionFetcher::ssh_options("user@devbox", Duration::from_secs(5)).unwrap();

        assert_eq!(options.timeout, Duration::from_secs(5));
        assert!(
            options
                .extra_args
                .windows(2)
                .any(|pair| pair == ["-o", "BatchMode=yes"])
        );
        assert!(
            options
                .extra_args
                .windows(2)
                .any(|pair| pair == ["-o", "ConnectTimeout=3"])
        );
        assert!(options.extra_args.iter().any(|arg| arg == "user@devbox"));
    }

    #[test]
    fn ssh_remote_command_prefers_json_v2_with_legacy_fallback() {
        let options =
            RemoteSessionFetcher::ssh_options("user@devbox", Duration::from_secs(5)).unwrap();
        let shell = options.extra_args.last().expect("shell string").as_str();

        let v2 = shell.find("codexbar sessions --json-v2").expect("v2 command");
        let v1 = shell.find("codexbar sessions --json ||").expect("v1 fallback");
        let bundled_v2 = shell.rfind("sessions --json-v2").expect("bundled v2 fallback");
        assert!(v2 < v1, "v2 negotiated before legacy PATH fallback");
        assert!(v1 < bundled_v2, "PATH fallback before bundled CLI");
        assert!(shell.ends_with("sessions --json'"), "bundled legacy fallback present");
        assert!(
            shell.starts_with("'codexbar sessions --json-v2 || "),
            "the whole chain reaches sh -lc as one shell word"
        );
        assert!(
            shell.contains("'\\''/Applications/CodexBar.app/Contents/Helpers/CodexBarCLI'\\'' sessions"),
            "bundled path quoting survives the outer quotes"
        );
    }

    #[tokio::test]
    async fn ssh_hosts_are_fetched_in_parallel_and_failures_are_isolated() {
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let results = tokio::time::timeout(
            Duration::from_secs(1),
            RemoteSessionFetcher::fetch_hosts_with(
                &[
                    "slow-a".to_string(),
                    "slow-b".to_string(),
                    "broken".to_string(),
                ],
                |host| {
                    let barrier = Arc::clone(&barrier);
                    async move {
                        if host == "broken" {
                            return Some(AgentSessionHostResult::failed(host, "unreachable"));
                        }
                        barrier.wait().await;
                        Some(AgentSessionHostResult::success(host, Vec::new()))
                    }
                },
            ),
        )
        .await
        .expect("hosts were fetched sequentially");

        assert_eq!(results.len(), 3);
        assert_eq!(
            results
                .iter()
                .filter(|result| result.error.is_some())
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|result| result.error.is_none())
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn disabled_discovery_returns_without_running_scanners() {
        let result = AgentSessionDiscovery::default()
            .scan(AgentSessionDiscoveryMode::Disabled)
            .await;

        assert_eq!(result, AgentSessionDiscoveryResult::Disabled);
    }

    type SpawnResponse = Result<CommandResult, CommandError>;

    /// Records every process the remote path asks to start, and answers from `respond`.
    struct RecordingSpawner {
        spawns: std::sync::Mutex<Vec<(String, Vec<String>)>>,
        respond: Box<dyn Fn(&str) -> SpawnResponse + Send + Sync>,
    }

    impl RecordingSpawner {
        fn new(respond: impl Fn(&str) -> SpawnResponse + Send + Sync + 'static) -> Arc<Self> {
            Arc::new(Self {
                spawns: std::sync::Mutex::new(Vec::new()),
                respond: Box::new(respond),
            })
        }

        fn binaries(&self) -> Vec<String> {
            self.spawns
                .lock()
                .unwrap()
                .iter()
                .map(|(binary, _)| binary.clone())
                .collect()
        }

        /// Host argument of every recorded `ssh` spawn (the word after `--`).
        fn ssh_hosts(&self) -> Vec<String> {
            self.spawns
                .lock()
                .unwrap()
                .iter()
                .filter(|(binary, _)| binary == "ssh")
                .filter_map(|(_, args)| {
                    let index = args.iter().position(|arg| arg == "--")?;
                    args.get(index + 1).cloned()
                })
                .collect()
        }
    }

    impl super::remote::RemoteProcessSpawner for RecordingSpawner {
        fn spawn(
            &self,
            binary: &str,
            options: &CommandOptions,
        ) -> Result<CommandResult, CommandError> {
            self.spawns
                .lock()
                .unwrap()
                .push((binary.to_string(), options.extra_args.clone()));
            (self.respond)(binary)
        }
    }

    fn ok_output(text: &str) -> Result<CommandResult, CommandError> {
        Ok(CommandResult {
            text: text.to_string(),
            stderr: String::new(),
            timed_out: false,
            exit_code: Some(0),
        })
    }

    const TAILSCALE_STATUS_WITH_AUTO_PEER: &str = r#"{
        "Self": {"DNSName": "this-pc.tailnet.ts.net."},
        "Peer": {"one": {"DNSName": "auto.example.invalid.", "Online": true}}
    }"#;

    /// A temp dir holding a standalone Tailscale CLI, plus a `PATH` that finds only it.
    fn tailscale_on_path() -> (tempfile::TempDir, std::ffi::OsString) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(super::remote::TAILSCALE_CLI_FILE_NAME),
            b"MZ\x90\x00",
        )
        .unwrap();
        let path = std::env::join_paths([dir.path()]).unwrap();
        (dir, path)
    }

    fn remote_context(
        gate: super::remote::RemoteDiscoveryGate,
        spawner: Arc<RecordingSpawner>,
        path_var: Option<std::ffi::OsString>,
    ) -> super::remote::RemoteContext {
        super::remote::RemoteContext {
            gate,
            spawner,
            path_var,
        }
    }

    fn gate_from(open: &Arc<std::sync::atomic::AtomicBool>) -> super::remote::RemoteDiscoveryGate {
        let open = Arc::clone(open);
        super::remote::RemoteDiscoveryGate::new(move || open.load(std::sync::atomic::Ordering::SeqCst))
    }

    fn open_gate(value: bool) -> Arc<std::sync::atomic::AtomicBool> {
        Arc::new(std::sync::atomic::AtomicBool::new(value))
    }

    #[tokio::test]
    async fn local_only_discovery_never_probes_tailscale_or_fetches_ssh() {
        let (_dir, path) = tailscale_on_path();
        let spawner = RecordingSpawner::new(|_| ok_output(TAILSCALE_STATUS_WITH_AUTO_PEER));
        let ctx = remote_context(
            super::remote::RemoteDiscoveryGate::new(|| true),
            spawner.clone(),
            Some(path),
        );

        let result = AgentSessionDiscovery::default()
            .scan_guarded(AgentSessionDiscoveryMode::LocalOnly, &ctx)
            .await;

        assert!(spawner.binaries().is_empty(), "no remote process may start");
        let AgentSessionDiscoveryResult::Hosts(hosts) = result else {
            panic!("local-only discovery should return the local host result");
        };
        assert_eq!(hosts.len(), 1);
        assert!(
            hosts
                .iter()
                .all(|host| host.host != "auto.example.invalid" && host.host != "tailscale")
        );
    }

    #[tokio::test]
    async fn enabled_discovery_merges_manual_and_tailscale_hosts_through_the_spawner() {
        let (_dir, path) = tailscale_on_path();
        let spawner = RecordingSpawner::new(|binary| {
            if binary == "ssh" {
                ok_output("[]")
            } else {
                ok_output(TAILSCALE_STATUS_WITH_AUTO_PEER)
            }
        });
        let ctx = remote_context(
            super::remote::RemoteDiscoveryGate::new(|| true),
            spawner.clone(),
            Some(path),
        );

        let result = AgentSessionDiscovery::default()
            .scan_guarded(
                AgentSessionDiscoveryMode::Enabled {
                    ssh_hosts: vec!["manual.example.invalid".to_string()],
                },
                &ctx,
            )
            .await;

        let mut ssh_hosts = spawner.ssh_hosts();
        ssh_hosts.sort();
        assert_eq!(
            ssh_hosts,
            vec![
                "auto.example.invalid".to_string(),
                "manual.example.invalid".to_string()
            ]
        );
        let AgentSessionDiscoveryResult::Hosts(hosts) = result else {
            panic!("enabled discovery should return host results");
        };
        assert_eq!(hosts.len(), 3, "local plus both remote hosts");
    }

    #[tokio::test]
    async fn enabled_mode_read_before_local_only_was_turned_on_spawns_nothing() {
        // The command read `Enabled` before the setting was written; by spawn time the gate is closed.
        let (_dir, path) = tailscale_on_path();
        let spawner = RecordingSpawner::new(|_| ok_output(TAILSCALE_STATUS_WITH_AUTO_PEER));
        let ctx = remote_context(
            super::remote::RemoteDiscoveryGate::new(|| false),
            spawner.clone(),
            Some(path),
        );

        let result = AgentSessionDiscovery::default()
            .scan_guarded(
                AgentSessionDiscoveryMode::Enabled {
                    ssh_hosts: vec!["manual.example.invalid".to_string()],
                },
                &ctx,
            )
            .await;

        assert!(spawner.binaries().is_empty(), "no ssh or tailscale spawn");
        let AgentSessionDiscoveryResult::Hosts(hosts) = result else {
            panic!("expected local-only host results");
        };
        assert_eq!(hosts.len(), 1);
    }

    #[tokio::test]
    async fn turning_local_only_on_mid_discovery_stops_later_spawns() {
        use std::sync::atomic::Ordering;

        // Enabled at start. Tailscale runs; the user turns Local-only on during that probe.
        let open = open_gate(true);
        let (_dir, path) = tailscale_on_path();
        let flip = Arc::clone(&open);
        let spawner = RecordingSpawner::new(move |binary| {
            if binary.ends_with(super::remote::TAILSCALE_CLI_FILE_NAME) {
                flip.store(false, Ordering::SeqCst);
            }
            ok_output(TAILSCALE_STATUS_WITH_AUTO_PEER)
        });
        let ctx = remote_context(gate_from(&open), spawner.clone(), Some(path));

        let result = AgentSessionDiscovery::default()
            .scan_guarded(
                AgentSessionDiscoveryMode::Enabled {
                    ssh_hosts: vec!["manual.example.invalid".to_string()],
                },
                &ctx,
            )
            .await;

        let binaries = spawner.binaries();
        assert_eq!(binaries.len(), 1, "only the Tailscale probe ran: {binaries:?}");
        assert!(binaries[0].ends_with(super::remote::TAILSCALE_CLI_FILE_NAME));
        assert!(spawner.ssh_hosts().is_empty(), "no ssh after the toggle");
        let AgentSessionDiscoveryResult::Hosts(hosts) = result else {
            panic!("expected local-only host results");
        };
        assert_eq!(hosts.len(), 1);
    }

    #[tokio::test]
    async fn ssh_results_gathered_before_local_only_turns_on_are_discarded() {
        use std::sync::atomic::Ordering;

        // The ssh child has already run and answered when the toggle lands. Its row must not appear.
        let open = open_gate(true);
        let flip = Arc::clone(&open);
        let spawner = RecordingSpawner::new(move |_| {
            flip.store(false, Ordering::SeqCst);
            ok_output("[]")
        });
        let ctx = remote_context(gate_from(&open), spawner.clone(), None);

        let result = AgentSessionDiscovery::default()
            .scan_guarded(
                AgentSessionDiscoveryMode::Enabled {
                    ssh_hosts: vec!["manual.example.invalid".to_string()],
                },
                &ctx,
            )
            .await;

        assert_eq!(spawner.ssh_hosts(), vec!["manual.example.invalid".to_string()]);
        let AgentSessionDiscoveryResult::Hosts(hosts) = result else {
            panic!("expected local-only host results");
        };
        assert_eq!(hosts.len(), 1, "remote rows dropped once local-only is on");
    }

    #[tokio::test]
    async fn spawn_remote_starts_nothing_while_the_gate_is_closed() {
        use std::sync::atomic::Ordering;

        let open = open_gate(false);
        let spawner = RecordingSpawner::new(|_| ok_output("[]"));
        let ctx = remote_context(gate_from(&open), spawner.clone(), None);

        let closed = super::remote::spawn_remote(&ctx, "ssh".to_string(), CommandOptions::default())
            .await;
        assert!(closed.is_none());
        assert!(spawner.binaries().is_empty());

        open.store(true, Ordering::SeqCst);
        let opened = super::remote::spawn_remote(&ctx, "ssh".to_string(), CommandOptions::default())
            .await;
        assert!(matches!(opened, Some(Ok(_))));
        assert_eq!(spawner.binaries(), vec!["ssh".to_string()]);
    }

    #[tokio::test]
    async fn cli_explicit_request_runs_remote_discovery_with_desktop_setting_off() {
        // `codexbar sessions --ssh-host` uses the explicit gate. Desktop settings are
        // off or missing here, and the requested host and Tailscale peer still run.
        let (_dir, path) = tailscale_on_path();
        let spawner = RecordingSpawner::new(|binary| {
            if binary == "ssh" {
                ok_output("[]")
            } else {
                ok_output(TAILSCALE_STATUS_WITH_AUTO_PEER)
            }
        });
        let ctx = remote_context(
            super::remote::RemoteDiscoveryGate::explicit_request(),
            spawner.clone(),
            Some(path),
        );
        assert!(!Settings::default().agent_sessions_remote_allowed());

        let result = AgentSessionDiscovery::default()
            .scan_guarded(
                AgentSessionDiscoveryMode::Enabled {
                    ssh_hosts: vec!["manual.example.invalid".to_string()],
                },
                &ctx,
            )
            .await;

        let binaries = spawner.binaries();
        assert_eq!(
            binaries.len(),
            3,
            "one Tailscale probe plus one ssh per host: {binaries:?}"
        );
        assert_eq!(
            binaries
                .iter()
                .filter(|binary| binary.ends_with(super::remote::TAILSCALE_CLI_FILE_NAME))
                .count(),
            1
        );
        let mut ssh_hosts = spawner.ssh_hosts();
        ssh_hosts.sort();
        assert_eq!(
            ssh_hosts,
            vec![
                "auto.example.invalid".to_string(),
                "manual.example.invalid".to_string()
            ]
        );
        let AgentSessionDiscoveryResult::Hosts(hosts) = result else {
            panic!("CLI discovery should return host results");
        };
        assert_eq!(hosts.len(), 3, "local plus both remote hosts");
    }

    #[tokio::test]
    async fn desktop_discovery_stays_blocked_while_the_setting_is_off_or_missing() {
        // Desktop gate: `Settings::default()` is what a missing or unreadable settings.json
        // resolves to, and it has Agent sessions off.
        let (_dir, path) = tailscale_on_path();
        let spawner = RecordingSpawner::new(|_| ok_output(TAILSCALE_STATUS_WITH_AUTO_PEER));
        let ctx = remote_context(
            super::remote::RemoteDiscoveryGate::new(|| {
                Settings::default().agent_sessions_remote_allowed()
            }),
            spawner.clone(),
            Some(path),
        );

        let result = AgentSessionDiscovery::default()
            .scan_guarded(
                AgentSessionDiscoveryMode::Enabled {
                    ssh_hosts: vec!["manual.example.invalid".to_string()],
                },
                &ctx,
            )
            .await;

        assert!(spawner.binaries().is_empty(), "no ssh or tailscale spawn");
        let AgentSessionDiscoveryResult::Hosts(hosts) = result else {
            panic!("expected local-only host results");
        };
        assert_eq!(hosts.len(), 1);
    }

    #[test]
    fn tailscale_cli_resolution_skips_gui_client_launchers_and_scripts() {
        let gui_dir = tempfile::tempdir().unwrap();
        let script_dir = tempfile::tempdir().unwrap();
        let cli_dir = tempfile::tempdir().unwrap();
        fs::write(gui_dir.path().join("tailscale-ipn.exe"), b"MZ\x90\x00").unwrap();
        fs::write(gui_dir.path().join("tailscale.cmd"), b"@echo off\r\n").unwrap();
        fs::write(
            script_dir.path().join(super::remote::TAILSCALE_CLI_FILE_NAME),
            b"#!/bin/sh\nexec tailscale-ipn \"$@\"\n",
        )
        .unwrap();
        let cli = cli_dir.path().join(super::remote::TAILSCALE_CLI_FILE_NAME);
        fs::write(&cli, b"MZ\x90\x00").unwrap();

        let path_var = std::env::join_paths([gui_dir.path(), script_dir.path(), cli_dir.path()])
            .unwrap();
        let resolved = super::remote::tailscale_cli_path(Some(path_var.as_os_str()));

        assert_eq!(resolved.as_deref(), cli.to_str());
        assert_eq!(super::remote::tailscale_cli_path(None), None);
    }

    #[test]
    fn tailscale_cli_resolution_returns_none_without_a_standalone_cli() {
        let gui_dir = tempfile::tempdir().unwrap();
        fs::write(gui_dir.path().join("tailscale-ipn.exe"), b"MZ\x90\x00").unwrap();
        let path_var = std::env::join_paths([gui_dir.path()]).unwrap();

        assert_eq!(
            super::remote::tailscale_cli_path(Some(path_var.as_os_str())),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn tailscale_cli_resolution_rejects_symlinks_into_other_binaries() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real-tailscale");
        fs::write(&target, b"MZ\x90\x00").unwrap();
        std::os::unix::fs::symlink(
            &target,
            dir.path().join(super::remote::TAILSCALE_CLI_FILE_NAME),
        )
        .unwrap();
        let path_var = std::env::join_paths([dir.path()]).unwrap();

        assert_eq!(
            super::remote::tailscale_cli_path(Some(path_var.as_os_str())),
            None
        );
    }

    /// Re-runs this test in a child whose working directory holds a fake Tailscale CLI with an
    /// MZ header, and whose PATH has only `.` and a relative directory. Resolution must return
    /// None: relative entries are dropped, so nothing is joined onto the working directory.
    #[test]
    fn tailscale_cli_resolution_ignores_planted_cli_in_working_directory() {
        const CHILD_ENV: &str = "CODEXBAR_TAILSCALE_RELATIVE_PATH_PROBE_CHILD";
        const CHILD_DONE: &str = "CODEXBAR_TAILSCALE_RELATIVE_PATH_PROBE_DONE";
        if std::env::var_os(CHILD_ENV).is_some() {
            assert_eq!(
                super::remote::tailscale_cli_path(std::env::var_os("PATH").as_deref()),
                None,
                "a relative PATH entry resolved a CLI in the working directory"
            );
            println!("{CHILD_DONE}");
            return;
        }
        let working_dir = tempfile::tempdir().unwrap();
        fs::write(
            working_dir.path().join(super::remote::TAILSCALE_CLI_FILE_NAME),
            b"MZ\x90\x00",
        )
        .unwrap();
        let path_var = std::env::join_paths([".", "relative-tailscale-dir"]).unwrap();
        let test_name = std::thread::current()
            .name()
            .expect("test harness names this thread")
            .to_string();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test_name, "--nocapture", "--test-threads=1"])
            .current_dir(working_dir.path())
            .env(CHILD_ENV, "1")
            .env("PATH", &path_var)
            .output()
            .expect("spawn probe child");
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains(CHILD_DONE),
            "probe child failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
