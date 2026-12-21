import * as Sentry from "@sentry/react";
import type { Breadcrumb, Event } from "@sentry/react";
import type { ErrorReportingConfigBridge } from "../types/bridge";
import { getErrorReportingConfig } from "./tauri";

export const BEARER = /(Bearer\s+)[^\s,;]+/gi;
export const BASIC_AUTH = /(\bauthorization"?\s*[:=]\s*"?\s*Basic\s+)[^\s",;]+/gi;
export const API_KEY_HEADER = /(\b(?:x-api-key|x-goog-api-key)\s*[:=]\s*)[^\s,;"]+/gi;
export const COOKIE_HEADER = /((?:cookie|set-cookie)\s*:\s*)[^\r\n]+/gi;
export const QUERY_SECRET =
  /([?&](?:token|code|device_code|verification_code|authorization_code|client_secret|api_key|access_token|refresh_token)=)[^&#\s]+/gi;
export const JSON_SECRET =
  /("?(?:api_key|apiKey|x-api-key|x-goog-api-key|token|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)"?\s*[:=]\s*")(?:[^"\\]|\\.)+"/gi;
export const SECRET_FIELD =
  /(\b(?:api_key|access_token|refresh_token|id_token|oauth_token|device_code|verification_code|authorization_code|client_secret|secret|password)\b\s*[:=]\s*)[^\s,;&"']+/gi;
export const API_KEY = /\b(?:sk|ghp|gho|github_pat|zai|nanogpt|openrouter|fk)-[A-Za-z0-9_-]{8,}\b/gi;
export const JWT = /\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}/g;
// Same rules as rust/src/error_reporting.rs: an apostrophe joins the account
// name only when a name character follows it, so a closing quote and the text
// after it survive. The lookbehind starts each backslash run once, so a long
// run without "users" stays linear.
export const WINDOWS_USER_DIR = /(?<!\\)(\\+users\\+)(?:[^\\/"'\r\n:*?<>|]|'[^\\/"'\s:*?<>|])+/gi;
export const UNIX_USER_DIR = /(\/(?:Users|home)\/)(?:[^/"'\r\n:]|'[^/"'\s:])+/g;
export const EMAIL = /[A-Z0-9._%+-]+(?:'[A-Z0-9._%+-]+)*@[A-Z0-9.-]+\.[A-Z]{2,}/gi;

const REDACTIONS: ReadonlyArray<[RegExp, string]> = [
  [BEARER, "$1[REDACTED]"],
  [BASIC_AUTH, "$1[REDACTED]"],
  [API_KEY_HEADER, "$1[REDACTED]"],
  [COOKIE_HEADER, "$1[REDACTED]"],
  [QUERY_SECRET, "$1[REDACTED]"],
  [JSON_SECRET, '$1[REDACTED]"'],
  [SECRET_FIELD, "$1[REDACTED]"],
  [API_KEY, "[REDACTED]"],
  [JWT, "[REDACTED]"],
  [WINDOWS_USER_DIR, "$1[USER]"],
  [UNIX_USER_DIR, "$1[USER]"],
  [EMAIL, "Hidden"],
];

const MAX_SCRUB_DEPTH = 6;

type Fields = { [key: string]: unknown };

export function redactText(value: string): string {
  let redacted = value;
  for (const [pattern, replacement] of REDACTIONS) {
    redacted = redacted.replace(pattern, replacement);
  }
  return redacted;
}

export function scrubUnknown(value: unknown, depth = 0): unknown {
  if (typeof value === "string") {
    return redactText(value);
  }
  if (depth >= MAX_SCRUB_DEPTH) {
    return "[TRUNCATED]";
  }
  if (Array.isArray(value)) {
    return value.map((item) => scrubUnknown(item, depth + 1));
  }
  if (value !== null && typeof value === "object") {
    const out: Fields = {};
    for (const [key, nested] of Object.entries(value)) {
      out[redactText(key)] = scrubUnknown(nested, depth + 1);
    }
    return out;
  }
  return value;
}

function scrubFields(fields: Fields): Fields {
  const out: Fields = {};
  for (const [key, value] of Object.entries(fields)) {
    out[redactText(key)] = scrubUnknown(value, 1);
  }
  return out;
}

export function scrubBreadcrumb(breadcrumb: Breadcrumb): Breadcrumb {
  if (typeof breadcrumb.message === "string") {
    breadcrumb.message = redactText(breadcrumb.message);
  }
  if (breadcrumb.data) {
    breadcrumb.data = scrubFields(breadcrumb.data);
  }
  return breadcrumb;
}

export function scrubEvent<T extends Event>(event: T): T {
  // Same object, concrete type: writing through `T` would need a cast per field.
  const target: Event = event;
  delete target.request;
  delete target.user;
  delete target.server_name;
  if (typeof target.message === "string") {
    target.message = redactText(target.message);
  }
  for (const value of target.exception?.values ?? []) {
    if (typeof value.value === "string") {
      value.value = redactText(value.value);
    }
    for (const frame of value.stacktrace?.frames ?? []) {
      if (typeof frame.filename === "string") {
        frame.filename = redactText(frame.filename);
      }
      if (typeof frame.abs_path === "string") {
        frame.abs_path = redactText(frame.abs_path);
      }
    }
  }
  if (target.breadcrumbs) {
    target.breadcrumbs = target.breadcrumbs.map(scrubBreadcrumb);
  }
  if (target.extra) {
    target.extra = scrubFields(target.extra);
  }
  if (typeof target.transaction === "string") {
    target.transaction = redactText(target.transaction);
  }
  if (target.tags) {
    target.tags = scrubFields(target.tags) as typeof target.tags;
  }
  const traceData = target.contexts?.trace?.data;
  if (target.contexts?.trace && traceData) {
    target.contexts.trace.data = scrubFields(traceData) as typeof traceData;
  }
  for (const span of target.spans ?? []) {
    if (typeof span.description === "string") {
      span.description = redactText(span.description);
    }
    if (span.data) {
      span.data = scrubFields(span.data) as typeof span.data;
    }
  }
  return event;
}

export async function initErrorReporting(
  dsn: string | undefined = import.meta.env.VITE_SENTRY_DSN,
  loadConfig: () => Promise<ErrorReportingConfigBridge> = getErrorReportingConfig,
): Promise<boolean> {
  if (!dsn?.trim()) {
    return false;
  }
  let config: ErrorReportingConfigBridge;
  try {
    config = await loadConfig();
  } catch {
    return false;
  }
  if (!config.enabled) {
    return false;
  }
  Sentry.init({
    dsn,
    release: config.release,
    environment: import.meta.env.DEV ? "development" : "production",
    // `dataCollection` replaces v10's `sendDefaultPii` in Sentry 11. Every
    // category it gates is turned off here, so the SDK gathers no cookies,
    // headers, query params, bodies or user info to begin with.
    dataCollection: {
      userInfo: false,
      cookies: false,
      httpHeaders: false,
      httpBodies: [],
      urlQueryParams: false,
      graphQL: { document: false, variables: false },
      genAI: { inputs: false, outputs: false },
      mcp: { inputs: false, outputs: false },
      databaseQueryData: false,
      queues: false,
      // No browser integration reads local variables today; off in case one ships.
      stackFrameVariables: false,
    },
    // The v11 default, "stream", batches spans and never calls
    // beforeSendTransaction, so they would leave the app unscrubbed.
    traceLifecycle: "static",
    tracesSampleRate: import.meta.env.DEV ? 1.0 : 0.1,
    tracePropagationTargets: [],
    integrations: (defaults) => [
      ...defaults.filter((integration) => integration.name !== "BrowserSession"),
      Sentry.browserTracingIntegration(),
    ],
    beforeSend: (event) => scrubEvent(event),
    beforeSendTransaction: (event) => scrubEvent(event),
    beforeBreadcrumb: (breadcrumb) => scrubBreadcrumb(breadcrumb),
  });
  return true;
}
