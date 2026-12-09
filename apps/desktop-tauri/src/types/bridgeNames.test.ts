// @vitest-environment node
import { readdirSync, readFileSync } from "node:fs";
import * as ts from "typescript";
import { describe, expect, it } from "vitest";
import { COMMANDS, EVENTS } from "./generated/bridgeNames";

const SRC = `${import.meta.dirname}/..`;

/** Bridge APIs and the position of their command or event name argument. */
const NAME_ARGUMENT: Record<string, number> = {
  invoke: 0,
  listen: 0,
  once: 0,
  emit: 0,
  emitTo: 1,
  useTauriEvent: 0,
};

/** The called function's name, for `f(...)` and `obj.f(...)`. */
function calleeName(callee: ts.Expression): string | undefined {
  if (ts.isIdentifier(callee)) return callee.text;
  if (ts.isPropertyAccessExpression(callee)) return callee.name.text;
  return undefined;
}

/** The literal text of a string or template argument, if it is one. */
function literalText(argument: ts.Expression | undefined): string | undefined {
  if (!argument) return undefined;
  if (ts.isStringLiteral(argument) || ts.isNoSubstitutionTemplateLiteral(argument)) return argument.text;
  if (ts.isTemplateExpression(argument)) return argument.head.text;
  return undefined;
}

/**
 * Command and event names passed as literals instead of `COMMANDS.*` /
 * `EVENTS.*`. The source is parsed, so comments and call-like text inside
 * strings are ignored. Plugin commands (`plugin:...`) are not in the
 * generated table and stay literal.
 */
export function literalBridgeNames(source: string, fileName = "scan.tsx"): string[] {
  // .ts and .tsx parse differently: `<T>expr` is a type assertion in .ts but JSX in .tsx.
  const kind = fileName.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const file = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest, false, kind);
  const found: string[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isCallExpression(node)) {
      const name = calleeName(node.expression);
      const index = name === undefined ? undefined : NAME_ARGUMENT[name];
      const text = index === undefined ? undefined : literalText(node.arguments[index]);
      if (text !== undefined && !text.startsWith("plugin:")) found.push(`${name}("${text}")`);
    }
    ts.forEachChild(node, visit);
  };
  visit(file);
  return found;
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

  it("checks the event argument of emitTo and ignores call-like text in strings", () => {
    const sample = [
      'emitTo("settings", EVENTS.SETTINGS_CHANGED);',
      'emitTo(target, "settings-changed");',
      'const path = "a//b"; listen("provider-updated", handler);',
      "const help = 'invoke(\"quit_app\")';",
      'const url = `https://example.invalid/${listen}`;',
    ].join("\n");
    expect(literalBridgeNames(sample)).toEqual([
      'emitTo("settings-changed")',
      'listen("provider-updated")',
    ]);
  });

  it("parses .ts files as TypeScript, where <T>expr is a type assertion", () => {
    const sample = 'const n = <number>1;\nlisten("provider-updated", handler);';
    expect(literalBridgeNames(sample, "hook.ts")).toEqual(['listen("provider-updated")']);
  });

  // Parses every production source, so allow for a loaded machine.
  it("finds no literal command or event names in production sources", () => {
    const found = productionSources(SRC).flatMap((file) =>
      literalBridgeNames(readFileSync(file, "utf8"), file).map((call) => `${file.slice(SRC.length + 1)}: ${call}`),
    );
    expect(found).toEqual([]);
  }, 30_000);

  it("keys every generated name by itself or its Rust constant", () => {
    for (const [key, name] of Object.entries(COMMANDS)) expect(name).toBe(key);
    for (const name of Object.values(EVENTS)) expect(name).toMatch(/^[a-z0-9-]+$/);
  });
});
