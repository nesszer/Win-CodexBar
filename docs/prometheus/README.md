# Codex Prometheus Monitoring

[English](README.md) | [简体中文](README.zh-CN.md)

Export Codex quota, reset-credit inventory, subscription dates, and collection health to Prometheus. Import the [English Grafana dashboard](../grafana/codexbar-codex-en.json) or the [Chinese dashboard](../grafana/codexbar-codex-zh.json). Both dashboards use the same metrics, layout, and default `weekly` quota window.

## Enable the endpoint

Enable Codex in Win-CodexBar settings. Run the packaged `codexbar-cli.exe` as the same Windows user as Codex CLI so it can read that user's credentials. Replace `YOUR_RANDOM_TOKEN` with the same long random token in both Command Prompt (`cmd`) windows.

In the first window, start the server and leave it running in the foreground.

```cmd
set CODEXBAR_DASHBOARD_TOKEN=YOUR_RANDOM_TOKEN
codexbar-cli.exe serve --host 127.0.0.1 --port 8081 --metrics
```

In the second window, set the token again and check the metrics endpoint.

```cmd
set CODEXBAR_DASHBOARD_TOKEN=YOUR_RANDOM_TOKEN
curl.exe -H "Authorization: Bearer %CODEXBAR_DASHBOARD_TOKEN%" http://127.0.0.1:8081/metrics
```

`/metrics` is disabled by default. When enabled, it shares the service's Bearer authentication and Host allowlist. A scrape reads cached collection results; it does not synchronously request provider data or refresh credentials. For remote scraping, put a TLS reverse proxy in front of the loopback listener, restrict access to the Prometheus host, and configure Prometheus to scrape the HTTPS address. Forward the Bearer authorization header and use the loopback listener's address for the upstream `Host` header so the Host allowlist accepts the proxied request.

The [scrape example](codexbar-scrape-example.yml) and [alert rules](codexbar-alerts.yml) use `job="codexbar"`. Replace the example targets and token-file path, and use `scheme: https` for a TLS proxy. Targets in one job share its authorization configuration; use separate jobs if nodes use different tokens and adjust the alert selectors accordingly. Merge the scrape job into your existing `prometheus.yml`. Copy `codexbar-alerts.yml` next to it (Prometheus resolves `rule_files` paths relative to the config file) or use the file's full path, and add it to the `rule_files` list, keeping any entries already there:

```yaml
rule_files:
  - codexbar-alerts.yml
```

Without that entry Prometheus scrapes the nodes but never loads the alerts. Validate with `promtool check config` and `promtool check rules` before reloading Prometheus.

Import either dashboard JSON through Grafana's dashboard import screen and select your Prometheus data source. Select one node or all nodes. The dashboard shows collection health, remaining quota, reset credits and their earliest expiry, quota-reset trends, and subscription end dates. Cost estimates and diagnostic details are grouped in a collapsed row. Quota metrics are ratios from `0` to `1`; Grafana displays them as percentages. Local cost estimates are not subscription charges.

## Subscription dates

The **Codex Subscription** table has two columns: **Node** and **Subscription end**. It is independent of the quota-window filter. The end-date query selects, in order:

1. The subscription API's explicit expiry date.
2. The next renewal date for an automatically renewing subscription.
3. The credential record's period end when the subscription API is unavailable.

A renewal date or a historical period end does not confirm when an account will stop working. Missing values are shown as **Not provided**, which does not mean the account has expired. The table omits subscription start dates, while the separate start metric remains available for custom queries.

| Field | Metric, with `provider="codex"` | Meaning |
| --- | --- | --- |
| `startsAt` | `codexbar_subscription_start_timestamp_seconds` | Explicit API start date, or an eligible credential-period start when the API is unavailable. |
| `expiresAt` | `codexbar_subscription_expiry_timestamp_seconds` | Explicit API expiry. Past expiry dates remain available for monitoring. |
| `renewsAt` | `codexbar_subscription_renewal_timestamp_seconds` | Next renewal date, exported separately from expiry. |
| Credential period end | `codexbar_subscription_period_end_timestamp_seconds` | Explicit `chatgpt_subscription_active_until` from the matching `id_token`; not a confirmed cancellation expiry. |
| Date source | `codexbar_subscription_dates_from_id_token` | `1` for a credential record, `0` for an API observation; omitted when no observation is available. |
| Credential record time | `codexbar_subscription_dates_recorded_timestamp_seconds` | The token's `iat`, when available; not the current collection time. |

All timestamp metrics use Unix seconds. The dashboard multiplies timestamps by `1000` for Grafana date formatting and uses the dashboard timezone, which defaults to the browser's local timezone.

### API and credential-period behavior

Keep **OpenAI web extras** enabled in settings; it is enabled by default. The subscription request uses existing credentials and sends a URL-encoded `account_id` query parameter together with the matching `ChatGPT-Account-Id` header to `/backend-api/subscriptions`. The CLI and managed-account request paths use the same account-scoping contract. Sending only the header can produce HTTP 400. The request keeps its eight-second timeout and optional-enrichment behavior: failure does not invalidate a successful quota collection.

A successful subscription response always takes priority, including an explicit empty response. If automatic renewal is enabled, `active_until` populates `renewsAt`, not `expiresAt`. The dashboard uses the separate renewal metric so that an old credential period does not replace the live renewal date.

When the API is unavailable, a successful OAuth usage collection can use explicitly recorded dates from the same `auth.json` file's `id_token`. The token's account ID must match the current credential account ID. Missing or mismatched identity, malformed dates, and an inverted period are rejected. PAT, API Key, and custom-backend paths do not use credential-period fallback. Only the explicit `chatgpt_subscription_active_start` and `chatgpt_subscription_active_until` claims provide period boundaries; JWT `exp`, quota resets, reset-credit expiry, and renewal dates are not inferred subscription expiry dates.

Credential records describe the period recorded when the token was issued and can become stale. They cannot establish the current renewal, cancellation, or subscription status. Do not alert that an account has expired solely because a credential-period end is in the past. The source and record-time metrics let custom queries distinguish these records. When Codex updates its own credentials, the next normal collection can read the newer record. Win-CodexBar does not modify credentials, read refresh tokens for this fallback, or trigger login.

The provider prepares a temporary subscription observation for the metrics projection. Credential-period data is not persisted, copied into the generic `subscription.expiresAt` field, or sent to desktop subscription-expiry notifications. Unknown dates are omitted from the corresponding metric families.

## Reset credits

`codexbar_reset_credits_available{provider="codex"}` is an inventory count: `0` means no credits remain; `-1` means unavailable, unsupported, or PAT mode. `codexbar_reset_credits_next_expiry_timestamp_seconds` is emitted only when available credits have a future expiry. It does not expose credit IDs.

Successful and unavailable reset-credit endpoint results are cached for ten minutes. A suspicious weekly quota reset can obtain an independent confirmation observation. Reset-credit expiry, quota reset time, and subscription expiry are separate concepts.

## Dashboard query validation

Both dashboards use the Prometheus data source's default interpolation for `${instance}` and `${job}`. This handles both regex escaping and PromQL string escaping. Do not replace it with the generic `${instance:regex}` or `${job:regex}` inside quoted selectors: Grafana 10.4.3 can produce a single backslash before an IP-address dot, causing an `unknown escape sequence` error.

From the repository root, run:

```cmd
python -B docs/grafana/test_queries.py
```

The regression checks cover single-node, multiple-node, all-node, and dotted job-name selections, plus matching English and Chinese panel behavior. Validate filtering and rendering in your Grafana deployment after import. The endpoint's authentication, response format, and status codes are documented in [OpenAPI](openapi.yaml).
