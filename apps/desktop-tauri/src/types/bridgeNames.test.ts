import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { COMMANDS, EVENTS } from "./generated/bridgeNames";

const SRC = `${import.meta.dirname}/..`;

/** A bridge call whose first argument is a string or template literal. */
const LITERAL_NAME_CALL =
  /\b(invoke|listen|once|emit|emitTo|useTauriEvent)\s*(?:<[^;]*?>)?\(\s*(["'`])([^"'`]*)\2/g;

function stripComments(source: string): string {
  return source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:])\/\/.*$/gm, "$1");
}

/**
 * Command and event names passed as literals instead of `COMMANDS.*` /
 * `EVENTS.*`. Plugin commands (`plugin:...`) are not in the generated table
 * and stay literal.
 */
export function literalBridgeNames(source: string): string[] {
  return [...stripComments(source).matchAll(LITERAL_NAME_CALL)]
    .filter((match) => !match[3].startsWith("plugin:"))
    .map((match) => `${match[1]}("${match[3]}")`);
}

function productionSources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = `${dir}/${entry.name}`;
    if (entry.isDirectory()) return entry.name === "generated" ? [] : productionSources(path);
    return /\.tsx?$/.test(entry.name) && !/\.(test|spec)\.tsx?$/.test(entry.name) ? [path] : [];
  });
}

describe("bridge name literals", () => {
  it("flags literal names in single-line, generic, multi-line and template calls", () => {
    const sample = [
      'invoke("get_bootstrap_state");',
      "invoke<Record<string, number>>('get_currency_rates', {});",
      "listen<ProviderUsageSnapshot>(\n  \"provider-updated\",\n  handler,\n);",
      "useTauriEvent(`settings-changed`, handler, []);",
      'once("refresh-complete", handler);',
    ].join("\n");
    expect(literalBridgeNames(sample)).toEqual([
      'invoke("get_bootstrap_state")',
      'invoke("get_currency_rates")',
      'listen("provider-updated")',
      'useTauriEvent("settings-changed")',
      'once("refresh-complete")',
    ]);
  });

  it("allows generated constants, plugin commands and comments", () => {
    const sample = [
      "invoke<void>(COMMANDS.quit_app);",
      "listen(EVENTS.SETTINGS_CHANGED, handler);",
      'invoke("plugin:window|close");',
      '// listen("provider-updated") used to be literal',
      '/** invoke("quit_app") */',
    ].join("\n");
    expect(literalBridgeNames(sample)).toEqual([]);
  });

  it("finds no literal command or event names in production sources", () => {
    const found = productionSources(SRC).flatMap((file) =>
      literalBridgeNames(readFileSync(file, "utf8")).map((call) => `${file.slice(SRC.length + 1)}: ${call}`),
    );
    expect(found).toEqual([]);
  });

  it("keys every generated name by itself or its Rust constant", () => {
    for (const [key, name] of Object.entries(COMMANDS)) expect(name).toBe(key);
    for (const name of Object.values(EVENTS)) expect(name).toMatch(/^[a-z0-9-]+$/);
  });
});
