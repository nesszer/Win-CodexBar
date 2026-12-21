// @vitest-environment node
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { TEST_PROVIDER_CATALOG } from "../../test/providerCatalog";
import { loadStyles, loadStylesheet, ruleBlock } from "../../test/styles";
import { PROVIDER_ICON_REGISTRY, brandColorOnDark, providerBarAccent } from "./providerIcons";

// Repository root, from apps/desktop-tauri/src/components/providers.
const REPO_ROOT = import.meta.dirname + "/../../../../../";

/**
 * The `spec(P::X, "cli", "Display", "#RRGGBB")` rows of the Rust provider spec
 * table in `rust/src/core/provider/spec.rs`, keyed by the lowercased variant
 * name (which is the registry id for every provider).
 */
function rustBrandColors(): Map<string, string> {
  const source = readFileSync(REPO_ROOT + "rust/src/core/provider/spec.rs", "utf8");
  const rows = new Map<string, string>();
  for (const match of source.matchAll(
    /spec\(\s*P::(\w+),\s*"[^"]*",\s*"[^"]*",\s*"(#[0-9A-Fa-f]{6})"/g,
  )) {
    rows.set(match[1].toLowerCase(), match[2].toLowerCase());
  }
  return rows;
}

/** `--chart-<id>: rgb(r, g, b);` provider tokens from styles.css, as hex. */
function chartTokens(): Array<[string, string]> {
  const css = loadStyles();
  const tokens: Array<[string, string]> = [];
  for (const match of css.matchAll(
    /--chart-([a-z0-9]+): rgb\((\d+), (\d+), (\d+)\);/g,
  )) {
    const hex = [match[2], match[3], match[4]]
      .map((channel) => Number(channel).toString(16).padStart(2, "0"))
      .join("");
    tokens.push([match[1], `#${hex}`]);
  }
  return tokens;
}

describe("provider icon registry", () => {
  it("has explicit icon metadata for every provider in the catalog", () => {
    for (const [id] of TEST_PROVIDER_CATALOG) {
      expect(PROVIDER_ICON_REGISTRY[id], id).toBeDefined();
    }
  });

  it("does not expose the retired Crof provider", () => {
    expect(PROVIDER_ICON_REGISTRY).not.toHaveProperty("crof");
  });

  it("keeps Vercel on a mid neutral instead of Mac white", () => {
    // User decision 2026-10-10: Mac #FFFFFF is invisible on the light track.
    expect(PROVIDER_ICON_REGISTRY.vercel.brandColor.toLowerCase()).toBe("#737373");
  });

  it("paints ElevenLabs bars in the label color, as Mac does", () => {
    expect(providerBarAccent("elevenlabs")).toBe("var(--text-primary, rgba(0, 0, 0, 0.85))");
    expect(providerBarAccent("ElevenLabs", null)).toBe("var(--text-primary, rgba(0, 0, 0, 0.85))");
    // The icon keeps its brand color.
    expect(PROVIDER_ICON_REGISTRY.elevenlabs.brandColor.toLowerCase()).toBe("#111827");
  });

  it("paints abliteration.ai bars in the label color and resolves its display name", () => {
    expect(providerBarAccent("abliteration")).toBe("var(--text-primary, rgba(0, 0, 0, 0.85))");
    expect(providerBarAccent("abliteration.ai")).toBe("var(--text-primary, rgba(0, 0, 0, 0.85))");
    expect(PROVIDER_ICON_REGISTRY.abliteration.brandColor.toLowerCase()).toBe("#1b1b1b");
    expect(PROVIDER_ICON_REGISTRY.abliteration.svgPath).toContain('fill="currentColor"');
  });

  it("paints OpenDesign bars in the label color, not its near-black brand color", () => {
    expect(providerBarAccent("opendesign")).toBe("var(--text-primary, rgba(0, 0, 0, 0.85))");
    expect(providerBarAccent("open-design")).toBe("var(--text-primary, rgba(0, 0, 0, 0.85))");
  });

  it("paints TrustedRouter bars in the label color and keeps its brand color", () => {
    expect(providerBarAccent("trustedrouter")).toBe("var(--text-primary, rgba(0, 0, 0, 0.85))");
    expect(PROVIDER_ICON_REGISTRY.trustedrouter.brandColor.toLowerCase()).toBe("#a9cdb9");
    expect(PROVIDER_ICON_REGISTRY.trustedrouter.svgPath).toContain('fill="currentColor"');
  });

  it("registers bf16.ai with its brand color, alias, and currentColor glyph", () => {
    expect(providerBarAccent("bf16")).toBe("#F7D147");
    expect(providerBarAccent("bf16.ai")).toBe("#F7D147");
    expect(PROVIDER_ICON_REGISTRY.bf16.brandColor.toLowerCase()).toBe("#f7d147");
    expect(PROVIDER_ICON_REGISTRY.bf16.svgPath).toContain('fill="currentColor"');
  });

  it("reads label-colored bars from the provider icon entry", () => {
    for (const id of ["elevenlabs", "abliteration", "trustedrouter"]) {
      expect(PROVIDER_ICON_REGISTRY[id].barColor).toBe("label");
      expect(providerBarAccent(id)).toBe("var(--text-primary, rgba(0, 0, 0, 0.85))");
    }
    expect(PROVIDER_ICON_REGISTRY.claude.barColor).toBeUndefined();
    expect(providerBarAccent("claude")).toBe(PROVIDER_ICON_REGISTRY.claude.brandColor);
    expect(providerBarAccent("elevenlabs", "#ff0000")).toBe("#ff0000");
  });

  it("uses the user's override, else the brand color, for card bars", () => {
    expect(providerBarAccent("claude")).toBe("#cc7c5e");
    expect(providerBarAccent("claude", "#123456")).toBe("#123456");
    expect(providerBarAccent("elevenlabs", "#ff0000")).toBe("#ff0000");
  });

  it("lifts only near-black brand colors on dark surfaces", () => {
    // Literal values: #111111 is 1.19:1 on #222222, #707070 is the first
    // 10% white mix that reaches 3:1.
    expect(brandColorOnDark("#111111")).toBe("#707070");
    expect(brandColorOnDark("#000000")).toBe("#808080");
    expect(brandColorOnDark("#111827")).toBe("#70747d");
    // Colors that already read on dark keep their exact value.
    expect(brandColorOnDark("#10a37f")).toBeNull();
    expect(brandColorOnDark("#2563eb")).toBeNull();
    expect(brandColorOnDark("#737373")).toBeNull();
    expect(brandColorOnDark("#4c00ff")).toBeNull();
    expect(brandColorOnDark("var(--mac-text)")).toBeNull();

    const lifted = Object.entries(PROVIDER_ICON_REGISTRY)
      .filter(([, icon]) => brandColorOnDark(icon.brandColor) !== null)
      .map(([id]) => id)
      .sort();
    expect(lifted).toEqual([
      "abliteration",
      "aixy",
      "deepinfra",
      "elevenlabs",
      "flora",
      "linkup",
      "manus",
      "opendesign",
      "parallel",
      "replicate",
      "soniox",
      "synthetic",
      "typesafe",
      "v0",
    ]);
  });

  it("keeps the brand color in light scopes and the lifted tint in dark ones", () => {
    const css = loadStyles();
    const dark = css.indexOf('[data-theme="dark"] .provider-icon {');
    const light = css.indexOf('[data-theme="light"] .provider-icon {');
    expect(dark).toBeGreaterThan(-1);
    // The tray panel nests data-theme="light" inside a dark document, so the
    // light rule must come later to win at equal specificity.
    expect(light).toBeGreaterThan(dark);
    expect(ruleBlock(css, '[data-theme="dark"] .provider-icon')).toContain(
      "var(--provider-brand-dark, var(--provider-brand",
    );
    expect(ruleBlock(css, '[data-theme="light"] .provider-icon')).not.toContain(
      "--provider-brand-dark",
    );

    const floatbar = loadStylesheet("floatbar/FloatBar.css");
    expect(ruleBlock(floatbar, ".floatbar .floatbar__provider-icon .provider-icon")).not.toContain(
      "--provider-brand-dark",
    );
    expect(
      ruleBlock(
        floatbar,
        ".floatbar--floating:not(.floatbar--light-bg) .floatbar__provider-icon .provider-icon",
      ),
    ).toContain("var(--provider-brand-dark, var(--provider-brand");
  });

  it("matches the Rust brand_color table for every provider", () => {
    const rust = rustBrandColors();
    expect(rust.size).toBeGreaterThan(0);
    expect([...rust.keys()].sort()).toEqual(Object.keys(PROVIDER_ICON_REGISTRY).sort());
    for (const [id, color] of rust) {
      expect(PROVIDER_ICON_REGISTRY[id]?.brandColor.toLowerCase(), id).toBe(color);
    }
  });

  it("keeps provider chart tokens on the brand color", () => {
    const checked = chartTokens().filter(([id]) => PROVIDER_ICON_REGISTRY[id] !== undefined);
    expect(checked.map(([id]) => id)).toEqual(
      expect.arrayContaining([
        "amp",
        "augment",
        "codebuff",
        "cursor",
        "deepgram",
        "deepseek",
        "grok",
        "groq",
        "kiro",
        "llmproxy",
        "mistral",
        "windsurf",
        "xai",
      ]),
    );
    for (const [id, color] of checked) {
      expect(color, `--chart-${id}`).toBe(PROVIDER_ICON_REGISTRY[id].brandColor.toLowerCase());
    }
  });
});
