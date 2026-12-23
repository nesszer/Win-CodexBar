//! Provider status-page health for the providers sidebar. Ports the Tauri
//! `status_poller.rs`: each full provider refresh polls the status pages of
//! the enabled providers while "Check provider status" is on, and unforced
//! polls run at most every `UNFORCED_POLL_SPACING`.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use codexbar::core::ProviderId;
use codexbar::settings::Settings;
use codexbar::status::{
    ProviderStatus, StatusIndicator, StatusSource, fetch_status, status_source,
};
use gpui::App;

/// Outer cap per source. `fetch_status` already times out at 10s like
/// upstream; this also bounds connect stalls the client timeout misses.
const POLL_TIMEOUT: Duration = Duration::from_secs(15);

/// Unforced refreshes poll a provider at most this often; forced ones always poll.
const UNFORCED_POLL_SPACING: Duration = Duration::from_secs(30);

const GRAY: u32 = 0x8e8e93;

type FetchResult = Result<ProviderStatus, String>;

/// Last known status per provider. Every poll takes a ticket; a result only
/// lands when its ticket is newer than the last one applied to that provider.
#[derive(Debug, Default)]
pub struct ProviderStatusCache {
    statuses: HashMap<ProviderId, ProviderStatus>,
    issued: u64,
    applied: HashMap<ProviderId, u64>,
    started: HashMap<ProviderId, Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusTicket {
    provider: ProviderId,
    seq: u64,
}

impl ProviderStatusCache {
    fn issue(&mut self, provider: ProviderId) -> StatusTicket {
        self.issued += 1;
        StatusTicket {
            provider,
            seq: self.issued,
        }
    }

    /// A failed fetch keeps the last good status and does not retire older
    /// polls still in flight: only a success is evidence. Returns whether the
    /// published status changed.
    fn apply(&mut self, ticket: StatusTicket, result: FetchResult) -> bool {
        let stale = self
            .applied
            .get(&ticket.provider)
            .is_some_and(|seq| *seq >= ticket.seq);
        let Ok(status) = result else {
            return false;
        };
        if stale {
            return false;
        }
        self.applied.insert(ticket.provider, ticket.seq);
        self.statuses.insert(ticket.provider, status.clone()) != Some(status)
    }

    pub fn get(&self, provider: ProviderId) -> Option<&ProviderStatus> {
        self.statuses.get(&provider)
    }
}

fn cache() -> MutexGuard<'static, ProviderStatusCache> {
    static CACHE: OnceLock<Mutex<ProviderStatusCache>> = OnceLock::new();
    CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The last status seen for `provider`, if any poll has succeeded.
pub fn current(provider: ProviderId) -> Option<ProviderStatus> {
    cache().get(provider).cloned()
}

/// The providers to poll: enabled ones with a status source, and none while
/// the switch is off.
fn targets(settings: &Settings, providers: &[ProviderId]) -> Vec<(ProviderId, StatusSource)> {
    if !settings.status_checks_enabled {
        return Vec::new();
    }
    let enabled = settings.get_enabled_provider_ids();
    providers
        .iter()
        .filter(|id| enabled.contains(id))
        .filter_map(|id| status_source(*id).map(|source| (*id, source)))
        .collect()
}

/// Issue tickets for the targets to poll now. An unforced poll skips
/// providers whose last poll started within `UNFORCED_POLL_SPACING`.
fn begin(
    cache: &mut ProviderStatusCache,
    targets: Vec<(ProviderId, StatusSource)>,
    now: Instant,
    force: bool,
) -> Vec<(StatusTicket, StatusSource)> {
    let mut tickets = Vec::with_capacity(targets.len());
    for (id, source) in targets {
        let recent = cache
            .started
            .get(&id)
            .is_some_and(|at| now.saturating_duration_since(*at) < UNFORCED_POLL_SPACING);
        if recent && !force {
            continue;
        }
        cache.started.insert(id, now);
        tickets.push((cache.issue(id), source));
    }
    tickets
}

/// Fetch each distinct source once (Codex and OpenAI API share a page,
/// Gemini and Antigravity share the Workspace feed), concurrently.
async fn poll<F, Fut>(
    tickets: Vec<(StatusTicket, StatusSource)>,
    fetch: F,
    limit: Duration,
) -> Vec<(StatusTicket, FetchResult)>
where
    F: Fn(StatusSource) -> Fut,
    Fut: Future<Output = FetchResult> + Send + 'static,
{
    let mut sources: Vec<StatusSource> = Vec::new();
    for (_, source) in &tickets {
        if !sources.contains(source) {
            sources.push(*source);
        }
    }
    let mut tasks = tokio::task::JoinSet::new();
    for source in sources {
        let request = fetch(source);
        tasks.spawn(async move {
            let result = tokio::time::timeout(limit, request)
                .await
                .unwrap_or_else(|_| Err("timeout".to_string()));
            (source, result)
        });
    }
    let mut fetched: HashMap<StatusSource, FetchResult> = HashMap::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok((source, result)) = joined {
            fetched.insert(source, result);
        }
    }
    tickets
        .into_iter()
        .map(|(ticket, source)| {
            let result = fetched
                .get(&source)
                .cloned()
                .unwrap_or_else(|| Err("fetch task failed".to_string()));
            (ticket, result)
        })
        .collect()
}

/// Apply results that are still wanted under the current settings. Returns
/// whether any published status changed.
fn finish(
    cache: &mut ProviderStatusCache,
    settings: &Settings,
    results: Vec<(StatusTicket, FetchResult)>,
) -> bool {
    let wanted: Vec<ProviderId> = targets(settings, &settings.get_enabled_provider_ids())
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let mut changed = false;
    for (ticket, result) in results {
        if !wanted.contains(&ticket.provider) {
            continue;
        }
        if let Err(error) = &result {
            eprintln!("status: {}: {error}", ticket.provider.cli_name());
        }
        changed |= cache.apply(ticket, result);
    }
    changed
}

/// Start a status poll for the enabled providers. Never blocks the UI: the
/// network wait runs on the background executor, and the window redraws only
/// when a published status changed.
pub fn spawn_poll(cx: &mut App, force: bool) {
    let settings = Settings::load();
    let tickets = begin(
        &mut cache(),
        targets(&settings, &settings.get_enabled_provider_ids()),
        Instant::now(),
        force,
    );
    if tickets.is_empty() {
        return;
    }
    let task = cx.background_executor().spawn(async move {
        let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        else {
            return false;
        };
        let results = rt.block_on(poll(tickets, fetch_status, POLL_TIMEOUT));
        let settings = Settings::load();
        finish(&mut cache(), &settings, results)
    });
    cx.spawn(async move |cx| {
        if task.await {
            cx.update(|cx| crate::store(cx).update(cx, |_, cx| cx.notify()));
        }
    })
    .detach();
}

/// Dot color for a provider's service status. No poll yet, and the
/// maintenance and unknown states, show gray; the rest follow the React dots.
pub fn dot_color(status: Option<&ProviderStatus>) -> u32 {
    match status.map(|s| s.indicator) {
        Some(StatusIndicator::Operational) => 0x30d158,
        Some(StatusIndicator::Minor) => 0xffd60a,
        Some(StatusIndicator::Major) => 0xff9f0a,
        Some(StatusIndicator::Critical) => 0xff453a,
        Some(StatusIndicator::Maintenance | StatusIndicator::Unknown) | None => GRAY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(indicator: StatusIndicator) -> ProviderStatus {
        ProviderStatus {
            indicator,
            description: None,
            updated_at: None,
        }
    }

    fn codex_source() -> StatusSource {
        status_source(ProviderId::Codex).expect("codex has a status page")
    }

    #[test]
    fn failed_fetch_keeps_last_good_status() {
        let mut cache = ProviderStatusCache::default();
        let good = cache.issue(ProviderId::Codex);
        assert!(cache.apply(good, Ok(status(StatusIndicator::Minor))));
        let failed = cache.issue(ProviderId::Codex);
        assert!(!cache.apply(failed, Err("timeout".to_string())));
        assert_eq!(
            cache.get(ProviderId::Codex),
            Some(&status(StatusIndicator::Minor))
        );
    }

    #[test]
    fn older_poll_cannot_overwrite_newer_result() {
        let mut cache = ProviderStatusCache::default();
        let older = cache.issue(ProviderId::Codex);
        let newer = cache.issue(ProviderId::Codex);
        assert!(cache.apply(newer, Ok(status(StatusIndicator::Major))));
        assert!(!cache.apply(older, Ok(status(StatusIndicator::Minor))));
        assert_eq!(
            cache.get(ProviderId::Codex),
            Some(&status(StatusIndicator::Major))
        );
    }

    #[test]
    fn newer_failure_does_not_retire_older_success() {
        let mut cache = ProviderStatusCache::default();
        let older = cache.issue(ProviderId::Codex);
        let newer = cache.issue(ProviderId::Codex);
        assert!(!cache.apply(newer, Err("timeout".to_string())));
        assert!(cache.apply(older, Ok(status(StatusIndicator::Minor))));
        assert_eq!(
            cache.get(ProviderId::Codex),
            Some(&status(StatusIndicator::Minor))
        );
    }

    #[test]
    fn unforced_poll_waits_out_spacing_and_forced_poll_does_not() {
        let mut cache = ProviderStatusCache::default();
        let start = Instant::now();
        let targets = || vec![(ProviderId::Codex, codex_source())];

        assert_eq!(begin(&mut cache, targets(), start, false).len(), 1);
        let ten_s = start + Duration::from_secs(10);
        assert!(begin(&mut cache, targets(), ten_s, false).is_empty());
        assert_eq!(begin(&mut cache, targets(), ten_s, true).len(), 1);
        // A forced poll restarts the spacing, as in the Tauri poller.
        assert!(
            begin(
                &mut cache,
                targets(),
                start + Duration::from_secs(31),
                false
            )
            .is_empty()
        );
        let forty_one_s = start + Duration::from_secs(41);
        assert_eq!(begin(&mut cache, targets(), forty_one_s, false).len(), 1);
    }
}
