// @vitest-environment node
import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// Reads the production frontend and its stylesheets from disk, the way
// src/test/styles.ts does, and checks for dead styles, unread custom
// properties and dangling animation names.
const SRC = `${import.meta.dirname}/..`;
const APP = `${SRC}/..`;

/** Every file under src/ except tests, generated code and the key groups. */
function walk(dir: string, out: string[] = []): string[] {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = `${dir}/${entry.name}`;
    if (entry.isDirectory()) {
      const skip =
        entry.name === "node_modules" ||
        entry.name === "generated" ||
        path === `${SRC}/test` ||
        path === `${SRC}/i18n/keyGroups`;
      if (!skip) walk(path, out);
    } else {
      out.push(path);
    }
  }
  return out;
}

function rel(path: string): string {
  return path.slice(SRC.length + 1);
}

const everyFile = walk(SRC);
const cssFiles = everyFile.filter((file) => file.endsWith(".css")).sort();
const productionFiles = [
  ...everyFile.filter(
    (file) => /\.(ts|tsx|html)$/.test(file) && !/\.test\.tsx?$/.test(file),
  ),
  `${APP}/index.html`,
  `${APP}/proof.html`,
];

function stripBlockComments(text: string): string {
  return text.replace(/\/\*[\s\S]*?\*\//g, "");
}

/** Source text with comments and import statements removed. */
function productionCode(path: string): string {
  return stripBlockComments(readFileSync(path, "utf8"))
    .split(/\r?\n/)
    .filter((line) => !line.trimStart().startsWith("//"))
    .join("\n")
    .replace(/^\s*import\b[\s\S]*?;/gm, "");
}

const STRING_LITERAL =
  /"((?:[^"\\\n]|\\.)*)"|'((?:[^'\\\n]|\\.)*)'|`((?:[^`\\]|\\.)*)`/g;

/** Every word inside a string or template literal of the production code. */
function stringWords(code: string): Set<string> {
  const words = new Set<string>();
  for (const match of code.matchAll(STRING_LITERAL)) {
    const body = match[1] ?? match[2] ?? match[3] ?? "";
    for (const word of body.match(/[A-Za-z0-9_-]+/g) ?? []) words.add(word);
  }
  return words;
}

const words = (() => {
  const all = new Set<string>();
  for (const file of productionFiles) {
    for (const word of stringWords(productionCode(file))) all.add(word);
  }
  return all;
})();

/** A class is used when a word equals it, or a word is a prefix or a suffix of it. */
function isUsed(cls: string): boolean {
  if (words.has(cls)) return true;
  for (const word of words) {
    // Prefix built from a variable, such as `${base}__bar` with a stem before.
    if (
      word.length > 4 &&
      /^[a-z]/.test(word) &&
      /(--|__|-)$/.test(word) &&
      cls.startsWith(word)
    ) {
      return true;
    }
    // Suffix built from a variable, such as `${classPrefix}__bar`.
    if (/^(__|--)[a-zA-Z]/.test(word) && cls.endsWith(word)) return true;
  }
  return false;
}

/** Selector preludes of every rule, with :not(...) and attribute text removed. */
function selectorsOf(css: string): string[] {
  const text = stripBlockComments(css);
  const selectors: string[] = [];
  for (const [, prelude] of text.matchAll(/([^{};]+)\{/g)) {
    const cleaned = prelude
      .replace(/:not\([^)]*\)/g, "")
      .replace(/\[[^\]]*\]/g, "");
    for (const part of cleaned.split(",")) {
      const selector = part.trim();
      if (selector) selectors.push(selector);
    }
  }
  return selectors;
}

function classesIn(selector: string): string[] {
  return (selector.match(/\.-?[_a-zA-Z][\w-]*/g) ?? []).map((token) =>
    token.slice(1),
  );
}

function readCss(file: string): string {
  return readFileSync(file, "utf8");
}

describe("stylesheet classes", () => {
  it("every class in the stylesheets is used", () => {
    const unused = new Set<string>();
    for (const file of cssFiles) {
      for (const selector of selectorsOf(readCss(file))) {
        for (const cls of classesIn(selector)) {
          if (!isUsed(cls)) unused.add(`${rel(file)}: .${cls}`);
        }
      }
    }
    expect([...unused].sort()).toEqual([]);
  });

  it("no selector uses the generic classes .grid, .stack, .summary or .spin", () => {
    const generic = new Set(["grid", "stack", "summary", "spin"]);
    const found = new Set<string>();
    for (const file of cssFiles) {
      for (const selector of selectorsOf(readCss(file))) {
        for (const cls of classesIn(selector)) {
          if (generic.has(cls)) found.add(`${rel(file)}: .${cls}`);
        }
      }
    }
    expect([...found].sort()).toEqual([]);
  });

  it("classes built from a prefix keep their rules", () => {
    const styled = new Set<string>();
    for (const file of cssFiles) {
      for (const selector of selectorsOf(readCss(file))) {
        for (const cls of classesIn(selector)) styled.add(cls);
      }
    }
    const built = [
      "openai-tpm__bar",
      "openai-tpm__bar--selected",
      "providers-sidebar__status--ok",
      "providers-sidebar__service--major",
      "floatbar__pill--warn",
      "update-banner--available",
      "panel-resize-handle--left",
      "settings-sidebar__chip--blue",
      "token-activity__cell--l4",
      "menu-surface--modern",
    ];
    expect(built.filter((cls) => !styled.has(cls))).toEqual([]);
  });
});

describe("custom properties", () => {
  it("every custom property is read", () => {
    const defined = new Set<string>();
    const cssAll: string[] = [];
    for (const file of cssFiles) {
      const text = stripBlockComments(readCss(file));
      cssAll.push(text);
      for (const [, name] of text.matchAll(/(?<![\w-])(--[\w-]+)\s*:/g)) defined.add(name);
    }
    const css = cssAll.join("\n");
    const code = productionFiles.map(productionCode).join("\n");
    const unread = [...defined]
      .filter((name) => {
        // chartPalette.ts builds the --chart-* names, so they are read there.
        if (name.startsWith("--chart-") && name !== "--chart-cost-fg") return false;
        const viaVar = new RegExp(`var\\(\\s*${name}(?![\\w-])`);
        const exact = new RegExp(`(?<![\\w-])${name}(?![\\w-])`);
        return !viaVar.test(css) && !exact.test(code);
      })
      .sort();
    expect(unread).toEqual([]);
  });

  // Names read today without a base definition. Known exceptions; the test
  // fails if the list drifts.
  const KNOWN_UNDEFINED: string[] = [
    "--activity-gap-fill", "--activity-gap-stroke", "--activity-l0", "--activity-l1",
    "--activity-l2", "--activity-l3", "--activity-l4", "--border-color", "--font-micro",
    "--mac-panel-bg", "--mac-panel-fill", "--menu-card-header-only-y",
    "--menu-card-section-y", "--menu-card-x", "--minimal-reset-later",
    "--minimal-reset-within-24h", "--minimal-reset-within-48h", "--provider-accent",
    "--surface-inset",
  ];

  it("every custom property that is read has a base definition", () => {
    const css = cssFiles.map((file) => stripBlockComments(readCss(file))).join("\n");
    const definedAt = new Map<string, Set<string>>();
    for (const [, prelude, body] of css.matchAll(/([^{};]+)\{([^{}]*)\}/g)) {
      const selectors = prelude.split(",").map((part) => part.trim().replace(/\s+/g, " "));
      for (const [, name] of body.matchAll(/(?<![\w-])(--[\w-]+)\s*:/g)) {
        const at = definedAt.get(name) ?? new Set<string>();
        for (const selector of selectors) at.add(selector);
        definedAt.set(name, at);
      }
    }
    const read = new Set<string>();
    for (const [, name] of css.matchAll(/var\(\s*(--[\w-]+)\s*\)/g)) read.add(name);
    const missing = [...read]
      .filter((name) => {
        const at = definedAt.get(name) ?? new Set<string>();
        if (name.startsWith("--mac-")) return !at.has(".menu-surface--tray");
        return !(
          at.has(":root") ||
          (at.has('[data-theme="light"]') && at.has('[data-theme="dark"]'))
        );
      })
      .sort();
    expect(missing).toEqual(KNOWN_UNDEFINED);
  });
});

describe("animations", () => {
  const KEYWORDS = new Set([
    "none", "infinite", "normal", "reverse", "alternate", "alternate-reverse",
    "forwards", "backwards", "both", "running", "paused", "ease", "ease-in",
    "ease-out", "ease-in-out", "linear", "step-start", "step-end", "initial",
    "inherit", "unset", "revert", "revert-layer",
  ]);

  // Animations that name keyframes no stylesheet defines today, with the file
  // that uses them. Known exceptions; the test fails if the list drifts.
  const KNOWN_MISSING: string[] = ["styles/tokens-and-forms.css: surfaceFadeIn"];

  it("every animation has its keyframes", () => {
    const keyframes = new Set<string>();
    const used = new Map<string, string>();
    for (const file of cssFiles) {
      const text = stripBlockComments(readCss(file));
      for (const [, name] of text.matchAll(/@(?:-webkit-)?keyframes\s+([\w-]+)/g)) {
        keyframes.add(name);
      }
      for (const [, value] of text.matchAll(
        /(?<![\w-])animation(?:-name)?\s*:\s*([^;{}]+)/g,
      )) {
        // Drop function arguments, such as var(...) or steps(...), before splitting.
        const stripped = value.replace(/\([^)]*\)/g, " ");
        for (const part of stripped.split(",")) {
          for (const token of part.trim().split(/\s+/)) {
            if (/^-?[_a-zA-Z][\w-]*$/.test(token) && !KEYWORDS.has(token)) {
              used.set(token, rel(file));
            }
          }
        }
      }
    }
    const missing = [...used]
      .filter(([name]) => !keyframes.has(name))
      .map(([name, file]) => `${file}: ${name}`)
      .sort();
    expect(missing).toEqual(KNOWN_MISSING);
  });
});
