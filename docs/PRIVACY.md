# Privacy policy

This is the privacy policy for **Win-CodexBar**, a Windows tray/desktop app that
displays AI provider usage quotas on your own machine. It applies to the
installer and portable builds published on
[GitHub Releases](https://github.com/nesszer/Win-CodexBar/releases).

Last updated: 2026-12-22.

## Summary

- Win-CodexBar sends **nothing** to project-controlled servers. There are none.
- **No usage analytics and no advertising SDKs.**
- **Error reports are off unless you turn them on.** If you do, crash and error
  reports go to the developers through Sentry, after the app strips the secrets
  and personal details it recognizes. See [Error reports](#error-reports-opt-in).
- Everything the app reads or stores stays on your device unless you
  use a provider, in which case the app talks to that provider's API using your
  credentials for it, or you turn on error reports.
- Update checks contact GitHub only, and public model prices and exchange rates
  are downloaded from two other services (details below). None of these requests
  carry identifiers or usage data.

## What the app collects

**Nothing, unless you turn on error reports.** The project operates no servers
or accounts of its own. With error reports off, no usage data, device
identifiers, provider metrics, credentials, or content leave your machine for
the developers.

### Error reports (opt-in)

**Send error reports** (Settings > Advanced > Privacy) is off by default. The
choice takes effect the next time the app starts, both when you turn it on and
when you turn it off. While it is on, the app sends these to
[Sentry](https://sentry.io), the error-tracking service the developers use:

- crashes and errors, with their stack traces;
- the app's own log lines at info, warning and error level, on their own and
  as the steps that led to an error;
- timings of app operations, for about one in ten operations;
- the app version, and basic system details such as the Windows version and
  processor type.

Before anything is sent, the app removes request contents, user details and the
computer name, and redacts API keys, tokens, cookies, email addresses and
Windows account folder names from the remaining text. This redaction works by
recognizing patterns, so it can miss some: a secret or personal detail in an
unusual format could remain in a report or log line. No screen recordings or
screenshots are sent. As with any internet connection, Sentry's servers can see
the IP address a report comes from; the app does not add it to the report.

## What stays on your disk

The app stores configuration and caches locally, under your Windows user
profile. Resolve the live locations with `codexbar config path` or see
[CONFIGURATION.md](CONFIGURATION.md).

### Settings and secrets — `%APPDATA%\CodexBar\`

| Store | Typical file | Contents |
|-------|--------------|----------|
| Settings | `settings.json` | Enabled providers, source choice per provider, UI/theme/refresh preferences, update settings |
| Manual cookies | `manual_cookies.json` | Cookie headers you paste in Settings for cookie-backed providers |
| API keys | `api_keys.json` | API keys you enter for key-based providers |
| Token accounts | `token-accounts.json` | Named API-token accounts you configure |
| Hooks | `hooks.json` | Optional local executable hooks you enable |

Secret material (API keys, manual cookies, token accounts) is read and written
through the app's secure-file layer, which applies user-scoped **Windows DPAPI**
protection where available; some credential types additionally use Windows
Credential Manager through keyring helpers. Secrets are never written to logs.

### Usage caches — `%LOCALAPPDATA%\CodexBar\`

| Store | Contents |
|-------|----------|
| `cost-usage\` | Local token-cost scan cache parsed from your own provider CLI logs |
| `cost-usage\claude-transcripts-v1.sqlite` | Parsed Claude transcript rows: transcript file paths, working-directory and session ids, message and request ids, model names, token counts and times. No prompt, tool-input, tool-output or file text is stored. Unix file mode 0600; on Windows it sits in the per-user `%LOCALAPPDATA%` folder |
| `*-cookie.json` | Short-lived per-provider cookie snapshots |
| `local-usage\codex-workspaces-v1.sqlite` | Codex Workspaces snapshot sidecar |
| `openai-dashboard.json`, widget/tray snapshots | Last-rendered usage display state |

Startup diagnostics go to `%TEMP%\codexbar_launch_<pid>.log` on launch failure
and contain no credentials.

All of the above can be deleted at any time: uninstall the app (or quit the
portable build) and remove `%APPDATA%\CodexBar\` and `%LOCALAPPDATA%\CodexBar\`.
Deleting these folders removes every trace the app wrote, including secrets.

### Browser cookies

If — and only if — you opt in per provider, the app reads cookies for that
provider's domain from your local Chrome (any channel), Chromium, Edge, Brave,
or Firefox profile (Chromium cookies are decrypted locally with your user
DPAPI key; Firefox cookies are read from its SQLite store). Cookies are used
only to call that provider's own web endpoints for usage data. See
[COOKIES.md](COOKIES.md).

## Network endpoints the app contacts

The app makes outbound connections only for the following purposes:

1. **Provider APIs you enable and configure.** Each enabled provider's usage
   quota is fetched from that provider's own API or web dashboard, using the
   credential type you chose (API key, OAuth token, browser/manual cookies, or
   the provider's local CLI). The set of providers and their strategies is
   documented in [PROVIDERS.md](PROVIDERS.md). Your credentials are sent only
   to the corresponding provider, subject to that provider's own privacy
   policy. Claude and Codex are enabled on a new install. The public *status
   pages* of enabled providers are also polled for incidents; "Check provider
   status" in Settings is on by default and turns this off.
2. **Release/update checks against GitHub.** Shortly after each start, and
   when you choose "Check for Updates…" from the About tab, the app sends a
   plain GET request to the GitHub Releases API
   (`https://api.github.com/repos/.../Win-CodexBar/releases`) to learn the
   latest version. It downloads the installer asset from `github.com` only with
   your approval, or if you enable automatic update downloads in Settings (off
   by default). The downloaded installer is applied only after its
   SHA-256 digest is re-verified against the digest GitHub computed for the
   release asset. Update requests contain no identifiers, no usage data, and
   no telemetry — they are ordinary GitHub API requests; GitHub's own privacy
   statement applies to them.
3. **Public price lists and exchange rates.** To estimate costs and convert
   currencies, the app downloads model prices from `models.dev` and exchange
   rates from `open.er-api.com`. These are plain GET requests with no usage
   data or credentials.
4. **Error reports, only if you turn them on.** Reports go to Sentry's servers
   at `sentry.io`. See [Error reports](#error-reports-opt-in).

There is no other update or reporting channel.

## Third-party data processors

**None by default.** If you turn on error reports, Sentry (Functional Software,
Inc.) processes them for the developers and stores them in the United States,
under [Sentry's privacy policy](https://sentry.io/privacy/). No analytics vendor
or other third party receives data from Win-CodexBar. The only other external
parties that ever see a request are (a) the AI providers you have enabled and
their status pages, (b) GitHub as the release host for updates and (c) the
public price and exchange-rate services listed above.

## Retention

- **Remote:** nothing, unless you turned on error reports. Sentry keeps errors
  for 90 days, log lines for 30 days, and a sample of the timings for up to
  13 months ([Sentry's retention periods](https://docs.sentry.io/security-legal-pii/security/data-retention-periods/)).
  Turning the setting off stops new reports from the next start.
- **Local:** settings and secrets persist until you change or delete them in
  the app; caches persist until refreshed or removed. You can erase everything
  at any time by deleting the `%APPDATA%\CodexBar\` and
  `%LOCALAPPDATA%\CodexBar\` folders described above.

## Diagnostics

If you generate a diagnostics bundle or report an issue, the app's
diagnostics expose provider/source/status metadata only — never raw cookies,
API keys, bearer tokens, or OAuth values. Review anything you paste into a
public issue regardless.

## Changes to this policy

Changes ship with the source tree in this file and are visible in git history;
material changes will also be noted in release notes.

## Contact

Questions or data concerns: open an issue at
<https://github.com/nesszer/Win-CodexBar/issues>.
