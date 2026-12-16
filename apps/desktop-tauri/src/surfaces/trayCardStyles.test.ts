// @vitest-environment node
import { describe, expect, it } from "vitest";
import { loadStyles, loadStylesheet, ruleBlock } from "../test/styles";

// jsdom never applies CSS, so these pin the card anatomy rules (spec 3.1-3.8, 5)
// in the stylesheet text.
const tray = loadStylesheet("surfaces/tray-card.css");
const modern = loadStylesheet("surfaces/tray-card-modern.css");
const base = loadStyles();
const main = loadStylesheet("main.tsx");

describe("tray card stylesheet", () => {
  it("loads after every other stylesheet so it wins the tray cascade", () => {
    const imports = [...main.matchAll(/^import "(.+\.css)";$/gm)].map((match) => match[1]);
    expect(imports[imports.length - 1]).toBe("./surfaces/tray-card.css");
  });

  it("scopes every rule to the tray surface", () => {
    const withoutComments = tray.replace(/\/\*[\s\S]*?\*\//g, "");
    const selectors = [...withoutComments.matchAll(/(^|})\s*([^{}@]+)\{/g)].map((m) =>
      m[2].trim(),
    );
    expect(selectors.length).toBeGreaterThan(20);
    for (const group of selectors) {
      for (const selector of group.split(",")) {
        expect(selector.trim(), group).toMatch(/^\.menu-surface--tray\b/);
      }
    }
  });

  it("never animates progress widths", () => {
    expect(tray).not.toMatch(/transition:[^;]*width/);
    expect(ruleBlock(tray, ".menu-surface--tray .card-extra__fill")).toContain(
      "background: var(--provider-accent)",
    );
  });
});

describe("per-surface tint token", () => {
  it("replaces the tray-only dark-tint overrides", () => {
    for (const selector of [
      ".menu-surface--tray .menu-card__copy-btn:hover",
      ".menu-surface--tray .update-banner__action:hover",
      ".menu-surface--tray .credential-btn",
      ".menu-surface--tray .provider-grid__item--more .provider-grid__icon-overview",
    ]) {
      expect(base).not.toContain(`${selector} {`);
    }
    expect(ruleBlock(base, ".menu-card__copy-btn:hover")).toContain("var(--surface-tint-rgb)");
    expect(ruleBlock(base, ".update-banner__action:hover")).toContain("var(--surface-tint-rgb)");
    expect(ruleBlock(base, ".credential-btn:hover:not(:disabled)")).toContain(
      "var(--surface-tint-rgb)",
    );
  });
});

describe("menu card hover highlight opt-out", () => {
  it("keeps keyboard selection and the native-style rows highlighted", () => {
    expect(base).not.toMatch(/hover-highlight-off[^{]*focus-visible\s*[,{]/);
    expect(base).not.toMatch(/hover-highlight-off \.menu-surface__footer-row[:\s{]/);
    expect(ruleBlock(base, ".menu-surface__footer-row:focus-visible::before")).toContain(
      "background: var(--mac-selection-bg)",
    );
  });
});

const MODERN = ".menu-surface--tray.menu-surface--modern";

describe("modern tray stylesheet", () => {
  it("loads before the classic tray stylesheet in both entry points", () => {
    for (const entry of ["main.tsx", "proof/main.tsx"]) {
      const imports = [...loadStylesheet(entry).matchAll(/^import "(.+\.css)";$/gm)].map(
        (match) => match[1].replace(/^\.\.?\//, ""),
      );
      expect(imports.indexOf("surfaces/tray-card-modern.css"), entry).toBeGreaterThan(-1);
      expect(imports.indexOf("surfaces/tray-card-modern.css"), entry).toBe(
        imports.indexOf("surfaces/tray-card.css") - 1,
      );
    }
  });

  it("scopes every rule to the modern look so the classic one is untouched", () => {
    const withoutComments = modern.replace(/\/\*[\s\S]*?\*\//g, "");
    const selectors = [...withoutComments.matchAll(/(^|})\s*([^{}@]+)\{/g)].map((m) => m[2].trim());
    expect(selectors.length).toBeGreaterThan(20);
    for (const group of selectors) {
      for (const selector of group.split(",")) {
        expect(selector.trim(), group).toMatch(/^\.menu-surface--tray\.menu-surface--modern\b/);
      }
    }
  });

  it("restyles the switcher: rounder pill and a tinted hover that spares the active tab", () => {
    const item = ruleBlock(modern, `${MODERN} .provider-grid__item`);
    expect(item).toContain("border-radius: 8px");
    expect(item).toContain("transition: none");
    expect(
      ruleBlock(modern, `${MODERN} .provider-grid__item:not(.provider-grid__item--active):hover`),
    ).toContain("rgba(40, 40, 110, 0.1)");
    expect(modern).not.toContain(`${MODERN} .provider-grid__item:hover`);
  });

  it("sizes the modern quota bar at 8px so the shared 6px rule does not clip it", () => {
    expect(ruleBlock(modern, `${MODERN} .menu-metric__progress`)).toContain("height: 8px");
    expect(tray).not.toMatch(/\.menu-metric__progress\s*\{/);
  });
});

describe("update banner progress and settings ok status styles", () => {
  it("draws the download progress as a 4px track with a width-transition fill", () => {
    const track = ruleBlock(base, ".update-banner__progress");
    expect(track).toContain("height: 4px");
    expect(track).toContain("border-radius: 2px");
    expect(track).toContain("background: var(--usage-bar-track)");
    const fill = ruleBlock(base, ".update-banner__progress-bar");
    expect(fill).toContain("background: var(--usage-bar-normal)");
    expect(fill).toContain("transition: width 0.3s ease");
  });

  it("lays out the downloading text and the action buttons", () => {
    const downloading = ruleBlock(base, ".update-banner__downloading");
    expect(downloading).toContain("display: flex");
    expect(downloading).toContain("flex-direction: column");
    expect(downloading).toContain("gap: 6px");
    const actions = ruleBlock(base, ".update-banner__actions");
    expect(actions).toContain("display: flex");
    expect(actions).toContain("gap: 6px");
  });

  it("colors the ok settings status with the positive status token", () => {
    expect(ruleBlock(base, ".settings-status--ok")).toContain("color: var(--provider-status-ok)");
  });
});

describe("dark tray panel frame", () => {
  const dark = loadStylesheet("surfaces/tray-card-dark.css");

  it("draws no frame of its own, like the Settings window", () => {
    // One token rule for both looks, then the modern look's own shadow rule.
    const tokens = ruleBlock(dark, '.tray-panel-reveal[data-theme="dark"] .menu-surface--tray');
    expect(tokens).toContain("--mac-panel-highlight: none;");
    // Transparent, not removed: the classic look keeps its 1px box, so nothing shifts.
    expect(tokens).toContain("--mac-panel-border: transparent;");
    expect(
      ruleBlock(dark, '.tray-panel-reveal[data-theme="dark"] .menu-surface--tray.menu-surface--modern'),
    ).toContain("box-shadow: none;");
  });

  it("uses the Settings window's background", () => {
    const appBg = ruleBlock(base, ":root").match(/--app-bg: (#[0-9a-f]{6});/)?.[1];
    expect(appBg).toBe("#1c1c1e");
    expect(ruleBlock(dark, ':root:has(.tray-panel-reveal[data-theme="dark"])')).toContain(
      `--mac-panel-bg: ${appBg};`,
    );
  });
});
