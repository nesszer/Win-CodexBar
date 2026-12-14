//! LiteLLM management-route payloads and their projection into a usage result.
//!
//! Wire shapes follow upstream `litellm.ts`: `/key/info` names the key's
//! `user_id` / `team_id`, then `/user/info` or `/team/info` supplies the
//! budgets. Returned IDs must match the key's IDs before anything is shown.
//!
//! Upstream reports the personal budget as the primary window and the key's
//! team budget as the secondary window, and either may be absent. A Windows
//! snapshot always has a primary lane, so the windows that exist fill the
//! lanes in that order (personal, then team) with their own labels, and a key
//! with no budget at all shows an informational "No budget set" lane.
//! A team key without a personal budget shows its member budget in the team
//! as the personal budget instead (upstream #4843).
//! Budget amounts are detail lines, never reset wording (upstream #3631).

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::core::{
    CostSnapshot, ProviderError, ProviderFetchResult, RateWindow, SubscriptionMetadata,
    UsageSnapshot,
};

#[derive(Deserialize)]
pub(super) struct KeyInfoResponse {
    info: KeyInfo,
}

#[derive(Deserialize)]
struct KeyInfo {
    user_id: Option<String>,
    team_id: Option<String>,
    expires: Option<String>,
    /// Type-checked like upstream, but not otherwise used.
    #[serde(rename = "key_name")]
    _key_name: Option<String>,
    #[serde(rename = "spend")]
    _spend: Option<f64>,
}

#[derive(Deserialize)]
pub(super) struct UserInfoResponse {
    user_id: Option<String>,
    user_info: UserInfo,
    teams: Option<Vec<Budget>>,
}

#[derive(Deserialize)]
struct UserInfo {
    user_id: Option<String>,
    user_email: Option<String>,
    user_alias: Option<String>,
    spend: Option<f64>,
    max_budget: Option<f64>,
    budget_reset_at: Option<String>,
    metadata: Option<UserMetadata>,
}

#[derive(Deserialize)]
struct UserMetadata {
    preferred_username: Option<Value>,
}

#[derive(Deserialize)]
pub(super) struct TeamInfoResponse {
    team_id: Option<String>,
    team_info: Budget,
}

#[derive(Deserialize)]
struct Budget {
    team_id: Option<String>,
    team_alias: Option<String>,
    spend: Option<f64>,
    max_budget: Option<f64>,
    budget_reset_at: Option<String>,
    /// Type-checked like upstream, but not otherwise used.
    #[serde(rename = "budget_duration")]
    _budget_duration: Option<String>,
    /// Read leniently: only the member budget depends on these rows.
    team_memberships: Option<Value>,
}

/// `/team/info` read to complete a member budget. Unlike
/// [`TeamInfoResponse`], a failure here drops only the member budget.
#[derive(Deserialize)]
pub(super) struct MemberTeamInfoResponse {
    team_id: Option<String>,
    team_info: MemberTeamInfo,
    team_memberships: Option<Value>,
}

#[derive(Deserialize)]
struct MemberTeamInfo {
    team_id: Option<String>,
    team_memberships: Option<Value>,
    team_member_budget_table: Option<MemberTable>,
}

#[derive(Deserialize)]
struct Membership {
    user_id: Option<String>,
    team_id: Option<String>,
    spend: Option<f64>,
    litellm_budget_table: Option<MemberTable>,
}

#[derive(Default, Deserialize)]
struct MemberTable {
    max_budget: Option<f64>,
    budget_reset_at: Option<String>,
}

/// The first row for this user in the key's team; a row without a `team_id`
/// belongs to the team that lists it. Malformed rows are an error.
fn find_member(
    rows: Option<Value>,
    user_id: &str,
    team_id: &str,
) -> Result<Option<Membership>, serde_json::Error> {
    let Some(rows @ Value::Array(_)) = rows else {
        return Ok(None);
    };
    let rows: Vec<Membership> = serde_json::from_value(rows)?;
    Ok(rows.into_iter().find(|row| {
        row.user_id.as_deref() == Some(user_id)
            && row.team_id.as_deref().is_none_or(|id| id == team_id)
    }))
}

/// A team member's budget: the member's own limit, else the team default,
/// paired only with spend in that team, never the user-wide spend.
struct MemberBudget {
    user_id: String,
    team_id: String,
    table: MemberTable,
    spend: Option<f64>,
}

impl MemberBudget {
    fn is_complete(&self) -> bool {
        self.table.max_budget.is_some() && self.spend.is_some()
    }

    /// Fill what `/user/info` lacked: the `/team/info` membership's own
    /// limit first, then the team default. `None` drops the member budget.
    fn completed_by(mut self, response: MemberTeamInfoResponse) -> Option<Self> {
        let info = response.team_info;
        let response_id = info.team_id.as_deref().or(response.team_id.as_deref());
        if response_id.is_some_and(|id| id != self.team_id) {
            return None;
        }
        let rows = info.team_memberships.or(response.team_memberships);
        let row = find_member(rows, &self.user_id, &self.team_id).ok()?;
        let (table, spend) = row.map_or((None, None), |row| (row.litellm_budget_table, row.spend));
        if self.table.max_budget.is_none() {
            self.table = table
                .filter(|table| table.max_budget.is_some())
                .or(info.team_member_budget_table)
                .unwrap_or_default();
        }
        self.spend = self.spend.or(spend);
        Some(self)
    }

    fn into_spend(self) -> Option<Spend> {
        let limit = self.table.max_budget.filter(|limit| *limit > 0.0)?;
        Some(Spend {
            spend: self.spend?,
            limit: Some(limit),
            reset: parse_date(self.table.budget_reset_at.as_deref()),
        })
    }
}

/// Identity and routing data read from `/key/info`.
pub(super) struct KeyBinding {
    pub user_id: Option<String>,
    pub team_id: Option<String>,
    expires: Option<DateTime<Utc>>,
}

/// A spend/budget pair with its optional reset instant.
struct Spend {
    spend: f64,
    limit: Option<f64>,
    reset: Option<DateTime<Utc>>,
}

impl Spend {
    fn budget(&self) -> Option<f64> {
        self.limit.filter(|limit| *limit > 0.0)
    }

    /// The budget window, or `None` without a positive budget. The amount is
    /// a detail line, so a missing reset never reads as "Resets $x / $y" and
    /// a real reset never hides the amount.
    fn window(&self, label: Option<&str>) -> Option<RateWindow> {
        let limit = self.budget()?;
        let mut window = RateWindow::new(self.spend / limit * 100.0);
        window.resets_at = self.reset;
        let detail = format!("{} / {}", usd(self.spend), usd(limit));
        window.reset_description = Some(match label {
            Some(label) => format!("{label}: {detail}"),
            None => detail,
        });
        Some(window.with_description_as_detail())
    }
}

struct TeamBudget {
    alias: Option<String>,
    spend: Spend,
}

impl TeamBudget {
    fn from_wire(budget: &Budget) -> Self {
        Self {
            alias: nonempty(budget.team_alias.clone()),
            spend: Spend {
                spend: budget.spend.unwrap_or(0.0),
                limit: budget.max_budget,
                reset: parse_date(budget.budget_reset_at.as_deref()),
            },
        }
    }

    fn window(&self) -> Option<RateWindow> {
        let label = match &self.alias {
            Some(alias) => format!("Team {alias}"),
            None => "Team".to_string(),
        };
        self.spend.window(Some(&label))
    }
}

/// Lane label for a team budget shown in the primary lane.
const TEAM_BUDGET: &str = "Team budget";
/// Informational lane text for a key without a personal or team budget.
const NO_BUDGET: &str = "No budget set";

/// Upstream fails with `LiteLLM parse error: <message>`. `ProviderError::Parse`
/// already displays as "Parse error: …", so only the provider name is added.
pub(super) fn parse_error(message: impl std::fmt::Display) -> ProviderError {
    ProviderError::Parse(format!("LiteLLM {message}"))
}

pub(super) const MISSING_KEY_IDS: &str = "key info did not include a user_id or team_id.";

pub(super) fn bind_key(response: KeyInfoResponse) -> Result<KeyBinding, ProviderError> {
    let info = response.info;
    let user_id = nonempty(info.user_id);
    let team_id = nonempty(info.team_id);
    if user_id.is_none() && team_id.is_none() {
        return Err(parse_error(MISSING_KEY_IDS));
    }
    Ok(KeyBinding {
        user_id,
        team_id,
        expires: parse_date(info.expires.as_deref()),
    })
}

/// `/user/info` read for a user-bound key, before the optional
/// `/team/info` read that completes a member budget.
pub(super) struct UserUsage {
    email: Option<String>,
    team: Option<TeamBudget>,
    personal: Spend,
    member: Option<MemberBudget>,
}

pub(super) fn read_user(
    key: &KeyBinding,
    user_id: &str,
    response: UserInfoResponse,
) -> Result<UserUsage, ProviderError> {
    let user = response.user_info;
    let response_id = user.user_id.as_deref().or(response.user_id.as_deref());
    if response_id.is_some_and(|id| id != user_id) {
        return Err(parse_error("user_id did not match /key/info"));
    }
    let preferred = user
        .metadata
        .and_then(|metadata| metadata.preferred_username)
        .and_then(|value| value.as_str().map(str::to_owned));
    let email = nonempty(user.user_email)
        .or_else(|| nonempty(user.user_alias))
        .or_else(|| nonempty(preferred));
    let mut team = None;
    let mut memberships = None;
    for mut wire in response.teams.unwrap_or_default() {
        let id = wire
            .team_id
            .as_deref()
            .ok_or_else(|| parse_error("missing team_id"))?;
        if team.is_none() && key.team_id.as_deref() == Some(id) {
            memberships = wire.team_memberships.take();
            team = Some(TeamBudget::from_wire(&wire));
        }
    }
    let personal = Spend {
        spend: user.spend.unwrap_or(0.0),
        limit: user.max_budget,
        reset: parse_date(user.budget_reset_at.as_deref()),
    };
    let member = match key.team_id.as_deref() {
        Some(team_id) if personal.budget().is_none() => {
            find_member(memberships, user_id, team_id).ok().map(|row| {
                let (table, spend) =
                    row.map_or((None, None), |row| (row.litellm_budget_table, row.spend));
                MemberBudget {
                    user_id: user_id.to_string(),
                    team_id: team_id.to_string(),
                    table: table.unwrap_or_default(),
                    spend,
                }
            })
        }
        _ => None,
    };
    Ok(UserUsage {
        email,
        team,
        personal,
        member,
    })
}

impl UserUsage {
    /// The team whose `/team/info` would complete the member budget.
    pub(super) fn member_team_to_read(&self) -> Option<&str> {
        self.member
            .as_ref()
            .filter(|member| !member.is_complete())
            .map(|member| member.team_id.as_str())
    }

    /// Complete the member budget; a failed read (`None`) drops it and keeps
    /// the budgets already read.
    pub(super) fn complete_member(&mut self, response: Option<MemberTeamInfoResponse>) {
        self.member = self
            .member
            .take()
            .zip(response)
            .and_then(|(member, response)| member.completed_by(response));
    }

    /// Project the personal (or member) budget plus the key's matching team.
    pub(super) fn into_result(self, key: &KeyBinding) -> ProviderFetchResult {
        let Self {
            email,
            team,
            personal,
            member,
        } = self;
        let personal = member
            .and_then(MemberBudget::into_spend)
            .unwrap_or(personal);
        let team_window = team.as_ref().and_then(TeamBudget::window);
        let mut snapshot = match (personal.window(None), team_window) {
            (Some(personal), team) => {
                let mut snapshot = UsageSnapshot::new(personal);
                if let Some(team) = team {
                    snapshot = snapshot.with_secondary(team);
                }
                snapshot
            }
            (None, Some(team)) => UsageSnapshot::new(team).with_primary_label(TEAM_BUDGET),
            (None, None) => UsageSnapshot::new(RateWindow::informational(NO_BUDGET)),
        };
        if let Some(email) = email {
            snapshot = snapshot.with_email(email);
        }
        if let Some(alias) = team.as_ref().and_then(|team| team.alias.as_deref()) {
            snapshot = snapshot.with_organization(alias);
        }
        finish(snapshot, key, &personal, "Personal")
    }
}

/// Project a team-only key: the team budget is the sole usage window.
pub(super) fn result_from_team(
    key: &KeyBinding,
    team_id: &str,
    response: TeamInfoResponse,
) -> Result<ProviderFetchResult, ProviderError> {
    let response_id = trimmed_id(response.team_info.team_id.as_deref())
        .or_else(|| trimmed_id(response.team_id.as_deref()));
    if response_id.is_some_and(|id| id != team_id) {
        return Err(parse_error("team_id did not match /key/info"));
    }
    let team = TeamBudget::from_wire(&response.team_info);
    let window = team
        .window()
        .unwrap_or_else(|| RateWindow::informational(NO_BUDGET));
    let mut snapshot = UsageSnapshot::new(window).with_primary_label(TEAM_BUDGET);
    if let Some(alias) = &team.alias {
        snapshot = snapshot.with_organization(alias);
    }
    Ok(finish(snapshot, key, &team.spend, "Team"))
}

fn finish(
    snapshot: UsageSnapshot,
    key: &KeyBinding,
    spend: &Spend,
    scope: &str,
) -> ProviderFetchResult {
    let mut snapshot = snapshot.with_login_method("api");
    if key.expires.is_some() {
        snapshot =
            snapshot.with_subscription(Some(SubscriptionMetadata::new(None, key.expires, None)));
    }
    // Budget resets carry no window length, so the shell's weekly pace
    // defaults would invent a pace upstream never shows.
    let mut result = ProviderFetchResult::new(snapshot, "api").with_non_authoritative_pace();
    let limit = spend.budget();
    if spend.spend > 0.0 || limit.is_some() {
        let kind = if limit.is_some() { "budget" } else { "spend" };
        let mut cost = CostSnapshot::new(spend.spend, "USD", format!("{scope} {kind}"));
        match limit {
            Some(limit) => cost = cost.with_limit(limit),
            // Upstream's "API spend" card: spend without a budget is the
            // only usage signal, so it stays visible like other API spend.
            None => cost = cost.always_visible(),
        }
        if let Some(reset) = spend.reset {
            cost = cost.with_resets_at(reset);
        }
        result = result.with_cost(cost);
    }
    result
}

/// Upstream `ctx.format.usd`: two decimals with thousands separators, and
/// `-$` for negative amounts.
fn usd(amount: f64) -> String {
    let fixed = format!("{:.2}", amount.abs());
    let (whole, cents) = fixed.split_once('.').unwrap_or((&fixed, "00"));
    let mut grouped = String::with_capacity(whole.len() + whole.len() / 3);
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if amount < 0.0 { "-$" } else { "$" };
    format!("{sign}{grouped}.{cents}")
}

fn trimmed_id(id: Option<&str>) -> Option<&str> {
    id.map(str::trim).filter(|id| !id.is_empty())
}

fn nonempty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Parse an ISO-8601 instant and drop anything unparseable, like upstream's
/// tolerant `date()` helper. A date-only value is UTC midnight, as in
/// JavaScript. A timestamp without an offset is also read as UTC, because
/// LiteLLM stores its budget times in UTC; upstream's JavaScript `Date` would
/// read it in the machine's local zone instead.
fn parse_date(value: Option<&str>) -> Option<DateTime<Utc>> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(raw)
        .map(|date| date.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
                .ok()
                .map(|date| date.and_utc())
        })
        .or_else(|| {
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .ok()
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|date| date.and_utc())
        })
}
