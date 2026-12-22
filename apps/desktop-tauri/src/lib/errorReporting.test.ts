import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";

vi.mock("@sentry/react", () => ({
  init: vi.fn(),
  browserTracingIntegration: vi.fn(() => ({ name: "BrowserTracing" })),
}));

import * as Sentry from "@sentry/react";
import type { Event } from "@sentry/react";
import {
  initErrorReporting,
  redactText,
  scrubBreadcrumb,
  scrubEvent,
  scrubUnknown,
} from "./errorReporting";

const DSN = "https://public@sentry.example.com/1";

describe("redactText", () => {
  it("redacts bearer tokens", () => {
    expect(redactText("Authorization: Bearer abc123def456")).toBe("Authorization: Bearer [REDACTED]");
  });

  it("redacts basic auth headers", () => {
    expect(redactText("authorization=Basic dXNlcjpwYXNzd29yZA")).toBe("authorization=Basic [REDACTED]");
  });

  it("redacts api key headers", () => {
    expect(redactText("x-api-key: supersecretvalue")).toBe("x-api-key: [REDACTED]");
  });

  it("redacts cookie headers", () => {
    expect(redactText("Cookie: sid=abc123; theme=dark")).toBe("Cookie: [REDACTED]");
  });

  it("redacts oauth codes in query strings", () => {
    expect(redactText("https://accounts.example.com/device?device_code=ABCD-1234&user_code=WXYZ")).toBe(
      "https://accounts.example.com/device?device_code=[REDACTED]&user_code=WXYZ",
    );
  });

  it("redacts quoted json secrets", () => {
    expect(redactText('{"api_key": "sk-abcdefghijklmnop"}')).toBe('{"api_key": "[REDACTED]"}');
  });

  it("redacts bare secret fields", () => {
    expect(redactText("reset the password = abcd1234 now")).toBe("reset the password = [REDACTED] now");
  });

  it("redacts provider api keys", () => {
    expect(redactText("stored key sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ")).toBe("stored key [REDACTED]");
  });

  it("redacts jwt tokens", () => {
    expect(
      redactText(
        "auth eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r",
      ),
    ).toBe("auth [REDACTED]");
  });

  it("redacts the windows user folder", () => {
    expect(redactText("C:\\Users\\Truong\\AppData\\Local\\log.txt")).toBe("C:\\Users\\[USER]\\AppData\\Local\\log.txt");
  });

  it("redacts the unix user folder", () => {
    expect(redactText("/Users/truong/.codex/sessions")).toBe("/Users/[USER]/.codex/sessions");
    expect(redactText("C:\\Users\\Jane Smith\\.claude")).toBe("C:\\Users\\[USER]\\.claude");
    expect(redactText("/home/Jane Smith/.claude")).toBe("/home/[USER]/.claude");
    expect(redactText("C:\\Users\\O'Brien\\x")).toBe("C:\\Users\\[USER]\\x");
    expect(redactText("/Users/O'Brien/x")).toBe("/Users/[USER]/x");
    const twoPaths = redactText("copy C:\\Users\\Alice to D:\\Users\\Bob\\f; /home/Carol to /home/Dave/g");
    for (const name of ["Alice", "Bob", "Carol", "Dave"]) expect(twoPaths).not.toContain(name);
  });

  it("redacts email addresses", () => {
    expect(redactText("mail me at a.user@corp.example.com")).toBe("mail me at Hidden");
    expect(redactText("to o'brien@example.com and 'jane@example.com'")).toBe("to Hidden and 'Hidden'");
  });

  it("hides the whole user folder name in quotes and odd names", () => {
    for (const input of [
      "open 'C:\\Users\\Alice': access denied",
      "open '/home/Alice': access denied",
      "C:\\Users\\O' Brien\\x and /home/O' Brien/x",
      "C:\\Users\\O''Brien\\x and /Users/O''Brien/x",
    ]) {
      const scrubbed = redactText(input);
      expect(scrubbed).not.toContain("Alice");
      expect(scrubbed).not.toContain("Brien");
    }
    expect(redactText('open "C:\\Users\\O\'Brien": denied')).toBe('open "C:\\Users\\[USER]": denied');
  });

  it("scrubs a long backslash run quickly", () => {
    const run = "\\".repeat(50_000) + "x";
    const started = performance.now();
    expect(redactText(run)).toBe(run);
    expect(performance.now() - started).toBeLessThan(500);
  });
});

describe("scrubUnknown", () => {
  it("redacts strings inside arrays and objects", () => {
    expect(scrubUnknown({ note: ["access_token=abc12345"] })).toEqual({
      note: ["access_token=[REDACTED]"],
    });
  });

  it("truncates below six levels", () => {
    expect(scrubUnknown({ a: { b: { c: { d: { e: { f: { g: "x" } } } } } } })).toEqual({
      a: { b: { c: { d: { e: { f: "[TRUNCATED]" } } } } },
    });
  });

  it("keeps non-string primitives", () => {
    expect(scrubUnknown({ count: 7, ok: true, missing: null })).toEqual({ count: 7, ok: true, missing: null });
  });
});

describe("scrubBreadcrumb", () => {
  it("redacts the message and the data", () => {
    expect(
      scrubBreadcrumb({ message: "Cookie: sid=abc123", data: { api_key: "sk-abcdefghijklmnop" } }),
    ).toEqual({ message: "Cookie: [REDACTED]", data: { api_key: "[REDACTED]" } });
  });
});

describe("scrubEvent", () => {
  function wireEvent(): Event {
    return {
      message: "fetch failed for a.user@corp.example.com",
      request: { url: "https://api.example.com/v1?token=abc123456" },
      user: { id: "a.user@corp.example.com" },
      server_name: "TRUONG-PC",
      exception: { values: [{ value: "bad api_key=sk-abcdefghijklmnop" }] },
      breadcrumbs: [{ message: "Bearer abcdef123456" }],
      extra: { authorization: "Bearer abcdef123456" },
      spans: [
        {
          description: "GET C:\\Users\\Truong\\.codex",
          op: "http.client",
          span_id: "aaaaaaaaaaaaaaaa",
          start_timestamp: 1,
          status: "ok",
          trace_id: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
          data: {},
        },
      ],
    };
  }

  it("drops request, user and server_name", () => {
    const scrubbed = scrubEvent(wireEvent());
    expect("request" in scrubbed).toBe(false);
    expect("user" in scrubbed).toBe(false);
    expect("server_name" in scrubbed).toBe(false);
  });

  it("redacts message, exception, breadcrumbs, extra and spans", () => {
    const scrubbed = scrubEvent(wireEvent());
    expect(scrubbed.message).toBe("fetch failed for Hidden");
    expect(scrubbed.exception?.values?.[0]?.value).toBe("bad api_key=[REDACTED]");
    expect(scrubbed.breadcrumbs?.[0]?.message).toBe("Bearer [REDACTED]");
    expect(scrubbed.extra).toEqual({ authorization: "Bearer [REDACTED]" });
    expect(scrubbed.spans?.[0]?.description).toBe("GET C:\\Users\\[USER]\\.codex");
  });

  it("redacts user folders in stack frame paths", () => {
    const event = wireEvent();
    event.exception = {
      values: [{ value: "boom", stacktrace: { frames: [{ filename: "C:\\Users\\Alice\\app.js", abs_path: "/home/Alice/app.js" }] } }],
    };
    const frame = scrubEvent(event).exception?.values?.[0]?.stacktrace?.frames?.[0];
    expect(frame?.filename).toBe("C:\\Users\\[USER]\\app.js");
    expect(frame?.abs_path).toBe("/home/[USER]/app.js");
  });
});

describe("initErrorReporting", () => {
  it("stays off without a build-time DSN", async () => {
    const loadConfig = vi.fn();
    expect(await initErrorReporting("", loadConfig)).toBe(false);
    expect(await initErrorReporting("   ", loadConfig)).toBe(false);
    expect(loadConfig).not.toHaveBeenCalled();
    expect(Sentry.init).not.toHaveBeenCalled();
  });

  it("stays off when the setting is off or the bridge fails", async () => {
    const off = vi.fn(async () => ({
      enabled: false,
      release: "codexbar@1.0.0",
      available: true,
    }));
    expect(await initErrorReporting(DSN, off)).toBe(false);
    expect(await initErrorReporting(DSN, () => Promise.reject(new Error("bridge down")))).toBe(false);
    expect(Sentry.init).not.toHaveBeenCalled();
  });

  it("initializes once when the setting is on", async () => {
    const loadConfig = vi.fn(async () => ({
      enabled: true,
      release: "codexbar@1.0.0",
      available: true,
    }));
    expect(await initErrorReporting(DSN, loadConfig)).toBe(true);
    expect(Sentry.init).toHaveBeenCalledTimes(1);

    const options = vi.mocked(Sentry.init).mock.calls[0]?.[0];
    expect(options?.dsn).toBe(DSN);
    expect(options?.release).toBe("codexbar@1.0.0");
    expect(options?.tracePropagationTargets).toEqual([]);
    expect(["development", "production"]).toContain(options?.environment);
  });

  it("runs transactions through the scrubber and collects no data by default", async () => {
    const loadConfig = vi.fn(async () => ({
      enabled: true,
      release: "codexbar@1.0.0",
      available: true,
    }));
    expect(await initErrorReporting(DSN, loadConfig)).toBe(true);

    const calls = vi.mocked(Sentry.init).mock.calls;
    const options = calls[calls.length - 1]?.[0];
    // Without "static" the SDK streams spans and never calls beforeSendTransaction.
    expect(options?.traceLifecycle).toBe("static");
    expect(options?.dataCollection).toEqual({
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
      stackFrameVariables: false,
    });
    expect(typeof options?.beforeSend).toBe("function");
    expect(typeof options?.beforeSendTransaction).toBe("function");

    const scrubbed = options?.beforeSendTransaction?.(
      {
        type: "transaction",
        transaction: "GET /?access_token=abc123secret",
        tags: { auth: "Bearer abc123secret" },
        contexts: { trace: { trace_id: "t", span_id: "s", data: { url: "https://example.com/?token=abc123secret" } } },
        spans: [
          {
            span_id: "a",
            trace_id: "t",
            start_timestamp: 0,
            status: "ok",
            description: "Bearer abc123secret",
            data: { "http.url": "https://example.com/?api_key=abc123secret" },
          },
        ],
      },
      {},
    );
    expect(JSON.stringify(await scrubbed)).not.toContain("abc123secret");
  });

  it("scrubs every event and breadcrumb it sends", async () => {
    const loadConfig = vi.fn(async () => ({
      enabled: true,
      release: "codexbar@1.0.0",
      available: true,
    }));
    expect(await initErrorReporting(DSN, loadConfig)).toBe(true);
    const options = vi.mocked(Sentry.init).mock.calls[0]?.[0];
    const sent = options?.beforeSend?.({ type: undefined, message: "Cookie: sid=abc123" }, {});
    expect(sent && "message" in sent ? sent.message : undefined).toBe("Cookie: [REDACTED]");
    expect(options?.beforeBreadcrumb?.({ message: "password = abcd1234" })).toEqual({
      message: "password = [REDACTED]",
    });
  });
});

describe("webview CSP", () => {
  it("lets the browser SDK reach Sentry ingest", () => {
    const conf = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8")) as {
      app: { security: { csp: string } };
    };
    const connectSrc = conf.app.security.csp
      .split(";")
      .map((directive) => directive.trim())
      .find((directive) => directive.startsWith("connect-src "));
    expect(connectSrc).toContain("https://*.ingest.us.sentry.io");
    expect(connectSrc).toContain("https://*.ingest.sentry.io");
  });
});
