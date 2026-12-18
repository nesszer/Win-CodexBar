#!/usr/bin/env node
/**
 * split.mjs — generator for the provider-group crate split (crate-split 8b prep).
 *
 * Subcommands:
 *   propose            Scan rust/providers, write rust/provider-groups/groups.json.
 *   check              Validate groups.json against the tree (exit 1 on problems).
 *   apply [--dry-run]  Move providers into rust/provider-groups/<group>/ crates.
 *
 * Layout produced (decided in 8a): rust/provider-kit holds shared helpers;
 * rust/provider-groups/<group>/ is package codexbar-providers-<group> (lib
 * codexbar_providers_<group>) whose src/lib.rs re-exports the kit's providers
 * and declares `pub mod <p>;` per member. The facade rust/providers keeps
 * non-provider modules and re-exports each group crate's providers.
 *
 * Node 24, node: built-ins only. Run from anywhere: paths resolve from --root
 * (default: the repo containing this script).
 */
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

export const MAX_GROUP_LINES = 20000;

/** Modules that never move into a group crate (facade or provider-kit). */
export const NEVER_GROUP = new Set([
  "chart",
  "dispatch",
  "dispatch_tests",
  "fetch_context_builder",
  "format",
  "http_util",
  "json",
  "test_support",
  "provider_registry_snapshot_tests",
  "fixtures",
]);

/** Pairs that must always share a location, even if detection misses them. */
export const FORCED_PAIRS = [
  ["codex", "openai"],
  ["groq", "openaiapi"],
  ["opencode", "opencodego"],
];

/** Providers that get a crate to themselves regardless of size. */
export const SINGLETON_GROUPS = ["claude", "antigravity"];

/**
 * Symbols that only exist in the facade crate (fetch_context_builder calls
 * instantiate_provider -> dispatch -> every provider, so it cannot move into
 * provider-kit or a group crate). A provider whose code mentions any of these
 * stays in rust/providers.
 */
const FACADE_RES = [
  /\bfetch_context_builder\b/,
  /\binstantiate_provider\b/,
  /\bbuild_fetch_context\b/,
  /\bmanual_cookie_fails_closed\b/,
  /\bprovider_cookie_domain\b/,
  /\btoken_account_session_is_passive\b/,
  /\btest_browser_cookie\b/,
  /\bcost_cli_extensions?\b/,
];

/** Facade modules whose `crate::providers::<name>` path marks facade need. */
const FACADE_MODULES = new Set(["dispatch", "fetch_context_builder"]);

const PROVIDERS_REL = path.join("rust", "providers", "src", "providers");
const GROUPS_REL = path.join("rust", "provider-groups");
const PROVIDER_KIT_REL = path.join("rust", "provider-kit");
const GROUPS_JSON_REL = path.join(GROUPS_REL, "groups.json");

// ---------------------------------------------------------------------------
// Tree scanning
// ---------------------------------------------------------------------------

function readText(file) {
  return fs.readFileSync(file, "utf8");
}

function countLines(text) {
  if (text.length === 0) return 0;
  const nl = (text.match(/\n/g) || []).length;
  return text.endsWith("\n") ? nl : nl + 1;
}

/** Parse facade providers/mod.rs: module declarations and `pub use` lines. */
export function parseFacadeMod(root) {
  const file = path.join(root, PROVIDERS_REL, "mod.rs");
  const text = readText(file);
  const lines = text.split("\n");
  const mods = [];
  const providerUseNames = new Set();
  for (const line of lines) {
    const m = line.match(/^\s*pub(?:\s*\([^)]*\))?\s+mod\s+([A-Za-z_]\w*)\s*;/);
    if (m) mods.push(m[1]);
    const u = line.match(/^\s*pub use ([A-Za-z_]\w*)::([^;]*);/);
    if (u && !u[1].startsWith("codexbar_providers_") && /Provider/.test(u[2])) {
      providerUseNames.add(u[1]);
    }
  }
  return { file, text, lines, mods, providerUseNames };
}

/** Providers declared by `pub use <name>::...Provider` lines in facade mod.rs. */
export function listProviders(root) {
  return parseFacadeMod(root).providerUseNames;
}

/** Group crates under rust/provider-groups/<g>/ with src/lib.rs. */
export function listGroupCrates(root) {
  const base = path.join(root, GROUPS_REL);
  const out = [];
  if (!fs.existsSync(base)) return out;
  for (const ent of fs.readdirSync(base, { withFileTypes: true }).sort((a, b) =>
    a.name.localeCompare(b.name),
  )) {
    if (!ent.isDirectory()) continue;
    const lib = path.join(base, ent.name, "src", "lib.rs");
    if (!fs.existsSync(lib)) continue;
    out.push({ name: ent.name, dir: path.join(base, ent.name), libFile: lib });
  }
  return out;
}

/** `pub mod <name>;` members inside a group crate's `pub mod providers { ... }`. */
export function groupCrateMembers(libText) {
  const block = libText.match(/pub mod providers\s*\{([\s\S]*?)\n\}/);
  if (!block) return [];
  return [...block[1].matchAll(/pub mod ([A-Za-z_]\w*)\s*;/g)].map((m) => m[1]);
}

/** All module names a group crate declares (providers + satellites). */
export function knownModules(root) {
  const facade = parseFacadeMod(root);
  const names = new Set(facade.mods);
  for (const p of facade.providerUseNames) names.add(p);
  for (const g of listGroupCrates(root)) {
    for (const m of groupCrateMembers(readText(g.libFile))) names.add(m);
  }
  return names;
}

/** Satellite modules: declared modules that are not providers and never group. */
export function listSatellites(root, providers) {
  const mods = new Set(parseFacadeMod(root).mods);
  for (const g of listGroupCrates(root)) {
    for (const m of groupCrateMembers(readText(g.libFile))) mods.add(m);
  }
  return new Set(
    [...mods].filter((m) => !providers.has(m) && !NEVER_GROUP.has(m)),
  );
}

/** Resolve a provider/satellite name to its .rs files in the current layout. */
export function moduleFiles(root, name) {
  const bases = [path.join(root, PROVIDERS_REL)];
  for (const g of listGroupCrates(root)) {
    bases.push(path.join(g.dir, "src", "providers"));
  }
  for (const base of bases) {
    const dir = path.join(base, name);
    const modFile = path.join(dir, "mod.rs");
    const file = path.join(base, `${name}.rs`);
    if (fs.existsSync(modFile)) return collectRs(dir);
    if (fs.existsSync(file) && fs.statSync(file).isFile()) return [file];
    if (fs.existsSync(dir) && fs.statSync(dir).isDirectory()) return collectRs(dir);
  }
  return [];
}

function collectRs(dir) {
  const out = [];
  (function walk(d) {
    for (const ent of fs.readdirSync(d, { withFileTypes: true })) {
      const f = path.join(d, ent.name);
      if (ent.isDirectory()) walk(f);
      else if (ent.name.endsWith(".rs")) out.push(f);
    }
  })(dir);
  return out.sort();
}

/** Module path segments for a .rs file under a providers/ root. */
function moduleSegments(file, providersRoot) {
  let rel = path.relative(providersRoot, file).split(path.sep);
  rel = rel.filter((s) => s !== "mod.rs");
  return ["providers", ...rel.map((s) => s.replace(/\.rs$/, ""))];
}

/**
 * Scan the tree: providers with line counts and files, satellites, the
 * provider/satellite link graph and facade signals. Works before and after
 * providers move into group crates.
 */
export function scanTree(root) {
  const providers = listProviders(root);
  const satellites = listSatellites(root, providers);
  const names = new Set([...providers, ...satellites]);
  const info = new Map(); // name -> {lines, files, home}
  const linkSet = new Set(); // "from->to"
  const links = []; // {from, to}
  const facadeSignals = new Set();

  const scanName = (name) => {
    const files = moduleFiles(root, name);
    let lines = 0;
    let blob = "";
    for (const f of files) {
      const text = readText(f);
      lines += countLines(text);
      blob += text + "\n";
    }
    const rel = files.length > 0 ? path.relative(root, files[0]) : "";
    const segs = rel.split(path.sep);
    const gi = segs.indexOf("provider-groups");
    const home = gi >= 0 ? segs[gi + 1] : "facade";
    info.set(name, { lines, files, home });

    if (FACADE_RES.some((re) => re.test(blob))) facadeSignals.add(name);

    const targets = new Set();
    const providersRoot = path.join(root, PROVIDERS_REL);
    const roots = [providersRoot];
    for (const g of listGroupCrates(root)) {
      roots.push(path.join(g.dir, "src", "providers"));
    }
    for (const f of files) {
      const text = readText(f);
      const rootFor = roots.find((r) => f.startsWith(r + path.sep));
      const segs = moduleSegments(f, rootFor || providersRoot);
      for (const m of text.matchAll(/crate::providers::([A-Za-z_]\w*)/g)) {
        targets.add(m[1]);
      }
      for (const m of text.matchAll(/crate::providers::\{([^}]*)\}/g)) {
        for (const part of m[1].split(",")) {
          const id = part.trim().split(/\s+as\s+/)[0].trim();
          if (/^[A-Za-z_]\w*$/.test(id)) targets.add(id);
        }
      }
      for (const m of text.matchAll(/((?:super::)+)([A-Za-z_]\w*)/g)) {
        const n = (m[1].match(/super::/g) || []).length;
        if (n === segs.length - 1) targets.add(m[2]);
      }
      for (const m of text.matchAll(/((?:super::)+)\{([^}]*)\}/g)) {
        const n = (m[1].match(/super::/g) || []).length;
        if (n === segs.length - 1) {
          for (const part of m[2].split(",")) {
            const id = part.trim().split(/\s+as\s+/)[0].trim();
            if (/^[A-Za-z_]\w*$/.test(id)) targets.add(id);
          }
        }
      }
    }
    for (const t of FACADE_MODULES) {
      if (targets.has(t)) facadeSignals.add(name);
    }
    for (const t of targets) {
      if (names.has(t) && t !== name && !linkSet.has(`${name}->${t}`)) {
        linkSet.add(`${name}->${t}`);
        links.push({ from: name, to: t });
      }
    }
  };

  for (const p of [...providers].sort()) scanName(p);
  for (const s of [...satellites].sort()) scanName(s);

  return { providers, satellites, names, info, links, facadeSignals };
}

// ---------------------------------------------------------------------------
// propose
// ---------------------------------------------------------------------------

function computeGroups(root) {
  const scan = scanTree(root);
  const { providers, satellites, info, facadeSignals } = scan;
  // Forced pairs act as links both ways, so propose never splits them even
  // when detection misses the reference.
  const known = (n) => providers.has(n) || satellites.has(n);
  const links = [
    ...scan.links,
    ...FORCED_PAIRS.filter(([a, b]) => known(a) && known(b)).flatMap(([a, b]) => [
      { from: a, to: b },
      { from: b, to: a },
    ]),
  ];

  // Locked nodes stay in rust/providers: providers that call facade-only
  // symbols, satellites that do, and anything that references a locked node
  // (a group crate cannot see the facade, so the referrer must stay too).
  // Propagation runs both ways along links until a fixpoint.
  const locked = new Set(
    [...providers, ...satellites].filter((n) => facadeSignals.has(n)),
  );
  let changed = true;
  while (changed) {
    changed = false;
    for (const { from, to } of links) {
      if (locked.has(to) && !locked.has(from)) {
        locked.add(from);
        changed = true;
      }
    }
  }
  const facade = new Set([...locked].filter((n) => providers.has(n)));

  // Union-find over unlocked providers + satellites. Every link between two
  // unlocked nodes binds them into one crate; locked sources impose no
  // constraint (the facade re-exports cover them).
  const parent = new Map();
  const find = (x) => {
    if (!parent.has(x)) parent.set(x, x);
    while (parent.get(x) !== x) {
      parent.set(x, parent.get(parent.get(x)));
      x = parent.get(x);
    }
    return x;
  };
  const union = (a, b) => {
    const ra = find(a);
    const rb = find(b);
    if (ra !== rb) parent.set(rb, ra);
  };
  const groupedProviders = [...providers].filter((p) => !locked.has(p));
  const groupedSatellites = [...satellites].filter((s) => !locked.has(s));
  for (const n of [...groupedProviders, ...groupedSatellites]) find(n);
  for (const { from, to } of links) {
    if (locked.has(from)) continue; // locked sources impose no grouping need
    const toProvider = providers.has(to) && !locked.has(to);
    const toSatellite = satellites.has(to) && !locked.has(to);
    if (toProvider || toSatellite) union(from, to);
  }

  const units = new Map(); // root -> {providers:Set, satellites:Set, weight}
  const unitOf = (name) => {
    const r = find(name);
    if (!units.has(r)) {
      units.set(r, { providers: new Set(), satellites: new Set(), weight: 0 });
    }
    return units.get(r);
  };
  for (const p of groupedProviders) {
    const u = unitOf(p);
    u.providers.add(p);
    u.weight += info.get(p)?.lines ?? 0;
  }
  for (const s of groupedSatellites) {
    const u = unitOf(s);
    u.satellites.add(s);
    u.weight += info.get(s)?.lines ?? 0;
  }

  // Drop units with no provider (satellites whose consumers all stayed in the
  // facade remain in rust/providers untouched).
  const candidates = [...units.values()].filter((u) => u.providers.size > 0);

  // Singleton groups first.
  const groups = {};
  const placed = new Set();
  for (const name of SINGLETON_GROUPS) {
    const unit = candidates.find((u) => u.providers.has(name));
    if (!unit) continue;
    groups[name] = [...unit.providers, ...unit.satellites].sort();
    placed.add(unit);
  }

  // Greedy balance, largest unit first; ties by smallest member name.
  const rest = candidates
    .filter((u) => !placed.has(u))
    .sort((a, b) => {
      if (b.weight !== a.weight) return b.weight - a.weight;
      const an = [...a.providers].sort()[0];
      const bn = [...b.providers].sort()[0];
      return an < bn ? -1 : an > bn ? 1 : 0;
    });
  const bins = [];
  for (const unit of rest) {
    let best = -1;
    for (let i = 0; i < bins.length; i++) {
      if (bins[i].weight + unit.weight <= MAX_GROUP_LINES) {
        if (best === -1 || bins[i].weight < bins[best].weight) best = i;
      }
    }
    if (best === -1) {
      bins.push({ weight: 0, members: [] });
      best = bins.length - 1;
    }
    bins[best].weight += unit.weight;
    bins[best].members.push(unit);
  }
  bins.forEach((bin, i) => {
    const key = `g${String(i + 1).padStart(2, "0")}`;
    const names = bin.members.flatMap((u) => [...u.providers, ...u.satellites]);
    groups[key] = [...new Set(names)].sort();
  });

  // Deterministic key order: singleton names in SINGLETON_GROUPS order, then gNN.
  const ordered = {};
  for (const k of SINGLETON_GROUPS) {
    if (groups[k]) ordered[k] = groups[k];
  }
  for (const k of Object.keys(groups).sort()) {
    if (!/^g\d+$/.test(k) && !SINGLETON_GROUPS.includes(k)) ordered[k] = groups[k];
  }
  for (const k of Object.keys(groups).sort()) {
    if (/^g\d+$/.test(k)) ordered[k] = groups[k];
  }

  return {
    groups: ordered,
    facade: [...facade].sort(),
  };
}

export function propose(root, { write = true } = {}) {
  const result = computeGroups(root);
  const file = path.join(root, GROUPS_JSON_REL);
  const text = JSON.stringify(result, null, 2) + "\n";
  if (write) {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
  }
  return { file, text, ...result };
}

// ---------------------------------------------------------------------------
// check
// ---------------------------------------------------------------------------

function loadGroupsJson(root) {
  const file = path.join(root, GROUPS_JSON_REL);
  if (!fs.existsSync(file)) {
    throw new Error(`groups.json not found at ${file}; run 'propose' first`);
  }
  return { file, data: JSON.parse(readText(file)) };
}

export function check(root) {
  const problems = [];
  let data;
  try {
    data = loadGroupsJson(root).data;
  } catch (e) {
    problems.push(e.message);
    report(problems);
    return problems;
  }
  const groups = data.groups && typeof data.groups === "object" ? data.groups : {};
  const facadeList = Array.isArray(data.facade) ? data.facade : [];

  const { providers, satellites, names, info, links } = scanTree(root);

  // Location of a name: its group key, "facade", or null when unlisted.
  // Unlisted satellites count as facade (they stay in rust/providers).
  const loc = new Map();
  for (const [g, members] of Object.entries(groups)) {
    for (const m of members) {
      if (loc.has(m)) {
        problems.push(`'${m}' is listed in more than one group ('${loc.get(m)}' and '${g}')`);
      } else {
        loc.set(m, g);
      }
    }
  }
  for (const f of facadeList) {
    if (loc.has(f)) {
      problems.push(`'${f}' is listed in group '${loc.get(f)}' and in facade`);
    } else {
      loc.set(f, "facade");
    }
  }
  const locationOf = (name) => {
    if (loc.has(name)) return loc.get(name);
    if (satellites.has(name)) return "facade";
    if (providers.has(name)) return null;
    return "facade";
  };

  // (a) every provider is in exactly one group or the facade.
  for (const p of [...providers].sort()) {
    const l = locationOf(p);
    if (l === null) problems.push(`provider '${p}' is in no group`);
  }

  // (b) groups.json names only known modules.
  const allListed = [...Object.values(groups).flat(), ...facadeList];
  for (const n of [...new Set(allListed)].sort()) {
    if (!names.has(n) && !providers.has(n) && !satellites.has(n)) {
      problems.push(`groups.json names '${n}' which is not a provider module`);
    } else if (NEVER_GROUP.has(n)) {
      problems.push(`groups.json names '${n}' which never moves into a group crate`);
    }
  }

  // (c) linked pairs must share a location. Detected links are directional:
  // a grouped source must colocate with its target; a facade source sees
  // every group through the facade re-exports. Forced pairs are symmetric.
  for (const { from, to } of links) {
    if (!providers.has(from)) continue; // satellite sources handled below
    const lf = locationOf(from);
    if (lf === null || lf === "facade") continue;
    const lt = locationOf(to);
    if (lt !== lf) {
      problems.push(
        `linked pair split: '${from}' is in group '${lf}' but '${to}' is in '${lt ?? "no group"}'`,
      );
    }
  }
  for (const { from, to } of links) {
    if (!satellites.has(from)) continue;
    const lf = locationOf(from);
    if (lf === null || lf === "facade") continue;
    const lt = locationOf(to);
    if (lt !== lf) {
      problems.push(
        `linked pair split: '${from}' is in group '${lf}' but '${to}' is in '${lt ?? "no group"}'`,
      );
    }
  }
  for (const [a, b] of FORCED_PAIRS) {
    const known = providers.has(a) || satellites.has(a);
    const knownB = providers.has(b) || satellites.has(b);
    if (!known || !knownB) continue;
    const la = locationOf(a);
    const lb = locationOf(b);
    if (la !== lb) {
      problems.push(`forced pair split: '${a}' is in '${la ?? "no group"}' but '${b}' is in '${lb ?? "no group"}'`);
    }
  }

  // (d) group size cap; single-provider groups are exempt.
  for (const [g, members] of Object.entries(groups).sort()) {
    const providerCount = members.filter((m) => providers.has(m)).length;
    const total = members.reduce((sum, m) => sum + (info.get(m)?.lines ?? 0), 0);
    if (providerCount > 1 && total > MAX_GROUP_LINES) {
      problems.push(
        `group '${g}' has ${providerCount} providers and ${total} lines (> ${MAX_GROUP_LINES})`,
      );
    }
  }

  report(problems);
  return problems;
}

function report(problems) {
  if (problems.length === 0) {
    console.log("provider-groups check: OK");
    return;
  }
  for (const p of problems) console.error(`provider-groups check: ${p}`);
}

// ---------------------------------------------------------------------------
// apply
// ---------------------------------------------------------------------------

function tomlSections(text) {
  const sections = new Map();
  let current = "__preamble__";
  let buf = [];
  for (const line of text.split("\n")) {
    const m = line.match(/^\[([^\]]+)\]\s*$/);
    if (m) {
      sections.set(current, buf.join("\n"));
      current = m[1];
      buf = [];
    } else {
      buf.push(line);
    }
  }
  sections.set(current, buf.join("\n"));
  return sections;
}

function sectionText(sections, name) {
  const t = sections.get(name);
  return t === undefined ? "" : t.replace(/^\n+|\s+$/g, "");
}

function escapeRe(s) {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Generate a group crate Cargo.toml. */
export function generateCargoToml(root, group, providersToml, claudeToml) {
  const libName = `codexbar_providers_${group.replace(/-/g, "_")}`;
  const pkgName = `codexbar-providers-${group}`;

  const prov = tomlSections(providersToml);
  const claude = claudeToml ? tomlSections(claudeToml) : null;

  // [package]: fields from the claude template when present, else providers.
  const pkgSrc = claude ? sectionText(claude, "package") : sectionText(prov, "package");
  const pkgLines = pkgSrc
    .split("\n")
    .filter((l) => l.trim() && !/^name\s*=/.test(l));
  const pkgBody = [`name = "${pkgName}"`, ...pkgLines].join("\n");

  const lib = [`name = "${libName}"`, 'path = "src/lib.rs"'].join("\n");

  // [features]: as the claude crate has them; else derive from providers with
  // codexbar-base/ feature refs moved onto codexbar-provider-kit/.
  let features;
  if (claude && claude.has("features")) {
    features = sectionText(claude, "features");
  } else {
    features = sectionText(prov, "features").replaceAll(
      "codexbar-base/",
      "codexbar-provider-kit/",
    );
  }

  // [dependencies] and friends: copied in full from rust/providers/Cargo.toml,
  // path ".." -> "../.." (group crates sit one level deeper), plus the kit.
  const fixPaths = (section) =>
    section
      .split("\n")
      .map((l) => l.replace(/path\s*=\s*"\.\."/, 'path = "../.."'))
      .join("\n");

  let deps = fixPaths(sectionText(prov, "dependencies"));
  deps = deps.replace(
    /(codexbar-base\s*=\s*\{[^\n]*\})/,
    `$1\ncodexbar-provider-kit = { path = "../../provider-kit" }`,
  );

  const targetDeps = fixPaths(
    sectionText(prov, "target.'cfg(windows)'.dependencies"),
  );
  let devDeps = fixPaths(sectionText(prov, "dev-dependencies"));
  if (devDeps && !/codexbar-provider-kit/.test(devDeps)) {
    devDeps += '\ncodexbar-provider-kit = { path = "../../provider-kit", features = ["test-support"] }';
  }

  const lintsSrc = claude && claude.has("lints")
    ? sectionText(claude, "lints")
    : sectionText(prov, "lints");

  const parts = [
    `[package]\n${pkgBody}`,
    `[lib]\n${lib}`,
  ];
  if (features) parts.push(`[features]\n${features}`);
  if (deps) parts.push(`[dependencies]\n${deps}`);
  if (targetDeps) parts.push(`[target.'cfg(windows)'.dependencies]\n${targetDeps}`);
  if (devDeps) parts.push(`[dev-dependencies]\n${devDeps}`);
  if (lintsSrc) parts.push(`[lints]\n${lintsSrc}`);
  return parts.join("\n\n") + "\n";
}

/** Generate a group crate src/lib.rs. */
export function generateLibRs(root, members) {
  const libFile = path.join(root, "rust", "providers", "src", "lib.rs");
  const header = fs
    .readFileSync(libFile, "utf8")
    .split("\n")
    .filter((l) => /^\s*(\/\/!|\/\/\/|#!\[)/.test(l))
    .join("\n");
  const mods = [...members].sort().map((m) => `    pub mod ${m};`).join("\n");
  return (
    `${header ? header + "\n\n" : ""}use codexbar_base::*;\n\n` +
    `pub mod providers {\n` +
    `    pub use codexbar_provider_kit::providers::*;\n` +
    `${mods}\n` +
    `}\n`
  );
}

/** Remove `pub mod <name>;` lines (plus attached #[...] attrs) from mod.rs. */
function removeModLines(lines, names) {
  const drop = new Set();
  for (let i = 0; i < lines.length; i++) {
    const m = lines[i].match(/^\s*pub(?:\s*\([^)]*\))?\s+mod\s+([A-Za-z_]\w*)\s*;/);
    if (m && names.has(m[1])) {
      drop.add(i);
      // Attach preceding attribute lines (never #![...]).
      for (let j = i - 1; j >= 0 && /^\s*#\[/.test(lines[j]); j--) drop.add(j);
    }
  }
  return lines.filter((_, i) => !drop.has(i));
}

/** Insert group re-export lines into the facade providers/mod.rs. */
function addGroupReexports(lines, groups) {
  const wanted = Object.keys(groups)
    .sort()
    .map((g) => {
      const lib = `codexbar_providers_${g.replace(/-/g, "_")}`;
      const members = [...new Set(groups[g])].sort().join(", ");
      return `pub use ${lib}::providers::{${members}};`;
    });
  const present = new Set(
    lines.map((l) => l.trim()).filter((l) => l.startsWith("pub use codexbar_providers_")),
  );
  const missing = wanted.filter((w) => !present.has(w));
  if (missing.length === 0) return lines;

  const out = [...lines];
  const anchor = out.findIndex((l) => l.includes("Re-export provider implementations"));
  const insertAt = anchor >= 0 ? anchor + 1 : out.length;
  // Skip a blank line right after the comment so re-exports sit tight.
  let at = insertAt;
  while (at < out.length && out[at].trim() === "") at++;
  out.splice(at, 0, ...missing);
  return out;
}

function updateFacadeMod(root, groups, dryRun, actions) {
  const file = path.join(root, PROVIDERS_REL, "mod.rs");
  const lines = readText(file).split("\n");
  const moved = new Set(Object.values(groups).flat());
  let next = removeModLines(lines, moved);
  next = addGroupReexports(next, groups);
  const text = next.join("\n");
  if (text !== readText(file)) {
    actions.push({ kind: "write", path: file, content: text });
    if (!dryRun) fs.writeFileSync(file, text);
  }
}

function updateRootCargo(root, groups, dryRun, actions) {
  const file = path.join(root, "Cargo.toml");
  let text = readText(file);
  const wanted = Object.keys(groups)
    .sort()
    .map((g) => `    "rust/provider-groups/${g}",`);
  const missing = wanted.filter((w) => !text.includes(w));
  if (missing.length === 0) return;
  const anchor = text.match(/^\s*"rust\/providers",\s*$/m);
  if (!anchor) {
    actions.push({ kind: "error", path: file, content: "no rust/providers member anchor" });
    return;
  }
  const at = text.indexOf(anchor[0]) + anchor[0].length;
  text = text.slice(0, at) + "\n" + missing.join("\n") + text.slice(at);
  actions.push({ kind: "write", path: file, content: text });
  if (!dryRun) fs.writeFileSync(file, text);
}

function updateLocalCheck(root, groups, dryRun, actions) {
  const file = path.join(root, "scripts", "local-check.ps1");
  if (!fs.existsSync(file)) return;
  let text = readText(file);
  const pkgs = ["codexbar-providers"]
    .concat(Object.keys(groups).sort().map((g) => `codexbar-providers-${g}`))
    .map((p) => `"-p", "${p}"`)
    .join(", ");
  const re = /('ci-tests-a'\s*\{\s*@\()[^)]*(\)\s*\})/;
  const m = text.match(re);
  if (!m) {
    actions.push({ kind: "error", path: file, content: "ci-tests-a arm not found" });
    return;
  }
  const next = `${m[1]}${pkgs}${m[2]}`;
  const replaced = text.replace(re, next);
  if (replaced !== text) {
    actions.push({ kind: "write", path: file, content: replaced });
    if (!dryRun) fs.writeFileSync(file, replaced);
  }
}

function updatePrecheckClippy(root, groups, dryRun, actions) {
  const file = path.join(root, "scripts", "precheck-win-clippy.sh");
  if (!fs.existsSync(file)) return;
  let text = readText(file);
  const flags = Object.keys(groups)
    .sort()
    .map((g) => ` -p codexbar-providers-${g}`)
    .join("");
  // Drop stale group flags, then re-insert the desired set after
  // `-p codexbar-providers` so reruns converge to identical text.
  let next = text.replace(/ -p codexbar-providers-[A-Za-z0-9_-]+/g, "");
  if (!next.includes(`-p codexbar-providers${flags}`)) {
    next = next.replace("-p codexbar-providers", `-p codexbar-providers${flags}`);
  }
  if (next !== text) {
    actions.push({ kind: "write", path: file, content: next });
    if (!dryRun) fs.writeFileSync(file, next);
  }
}

export function apply(root, { dryRun = false } = {}) {
  const kit = path.join(root, PROVIDER_KIT_REL);
  if (!fs.existsSync(kit)) {
    console.error(
      `apply: ${PROVIDER_KIT_REL} does not exist; the provider-kit crate (piece 8a) must land first`,
    );
    return 2;
  }
  let data;
  try {
    data = loadGroupsJson(root).data;
  } catch (e) {
    console.error(`apply: ${e.message}`);
    return 1;
  }
  const groups = data.groups || {};

  const actions = [];
  const providersTomlPath = path.join(root, "rust", "providers", "Cargo.toml");
  const providersToml = readText(providersTomlPath);
  const claudeTomlPath = path.join(root, GROUPS_REL, "claude", "Cargo.toml");
  const claudeToml = fs.existsSync(claudeTomlPath)
    ? readText(claudeTomlPath)
    : null;

  const git = (args) =>
    execFileSync("git", ["-C", root, ...args], { stdio: ["ignore", "pipe", "pipe"] });

  const doMv = (src, dst) => {
    actions.push({ kind: "mv", from: src, to: dst });
    if (!dryRun) {
      fs.mkdirSync(path.join(root, path.dirname(dst)), { recursive: true });
      git(["mv", src, dst]);
    }
  };

  const writeFile = (file, content) => {
    const cur = fs.existsSync(file) ? readText(file) : null;
    if (cur === content) return;
    actions.push({ kind: "write", path: file, content });
    if (!dryRun) {
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, content);
    }
  };

  for (const group of Object.keys(groups).sort()) {
    const members = [...new Set(groups[group])].sort();
    const crateDir = path.join(root, GROUPS_REL, group);
    const provDir = path.join(crateDir, "src", "providers");
    for (const m of members) {
      const alreadyDir = path.join(provDir, m);
      const alreadyFile = path.join(provDir, `${m}.rs`);
      const isDir = fs.existsSync(alreadyDir) && fs.statSync(alreadyDir).isDirectory();
      const isFile = fs.existsSync(alreadyFile);

      if (!isDir && !isFile) {
        const srcDir = path.join(root, PROVIDERS_REL, m);
        const srcFile = path.join(root, PROVIDERS_REL, `${m}.rs`);
        const srcMod = path.join(srcDir, "mod.rs");
        if (
          fs.existsSync(srcDir) &&
          fs.statSync(srcDir).isDirectory() &&
          fs.existsSync(srcMod)
        ) {
          doMv(path.relative(root, srcDir), path.relative(root, alreadyDir));
        } else if (fs.existsSync(srcFile)) {
          doMv(path.relative(root, srcFile), path.relative(root, alreadyFile));
        } else {
          actions.push({
            kind: "error",
            path: srcDir,
            content: `member '${m}' of group '${group}' not found under ${PROVIDERS_REL}`,
          });
        }
      }

      // Fixtures move independently so a rerun after a partial apply still
      // picks them up.
      const fixDir = path.join(root, PROVIDERS_REL, "fixtures", m);
      const fixDst = path.join(provDir, "fixtures", m);
      if (fs.existsSync(fixDir) && !fs.existsSync(fixDst)) {
        doMv(path.relative(root, fixDir), path.relative(root, fixDst));
      }
    }

    writeFile(
      path.join(crateDir, "Cargo.toml"),
      generateCargoToml(root, group, providersToml, claudeToml),
    );
    writeFile(path.join(crateDir, "src", "lib.rs"), generateLibRs(root, members));
  }

  updateFacadeMod(root, groups, dryRun, actions);
  updateRootCargo(root, groups, dryRun, actions);
  updateLocalCheck(root, groups, dryRun, actions);
  updatePrecheckClippy(root, groups, dryRun, actions);

  for (const a of actions) {
    if (a.kind === "mv") console.log(`mv ${a.from} -> ${a.to}`);
    else if (a.kind === "write") console.log(`write ${path.relative(root, a.path)}`);
    else console.error(`apply: ${a.content} (${a.path})`);
  }
  const errors = actions.filter((a) => a.kind === "error");
  if (errors.length > 0) return 1;
  if (actions.length === 0) console.log("apply: nothing to do");
  return 0;
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

function main() {
  const args = process.argv.slice(2);
  let root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
  const rest = [];
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--root") root = path.resolve(args[++i]);
    else rest.push(args[i]);
  }
  const [cmd, ...cmdArgs] = rest;
  if (cmd === "propose") {
    const r = propose(root);
    console.log(`wrote ${path.relative(root, r.file)}`);
    for (const [g, members] of Object.entries(r.groups)) {
      console.log(`  ${g}: ${members.length} modules`);
    }
    console.log(`  facade: ${r.facade.length} providers`);
    return 0;
  }
  if (cmd === "check") return check(root).length === 0 ? 0 : 1;
  if (cmd === "apply") {
    return apply(root, { dryRun: cmdArgs.includes("--dry-run") });
  }
  console.error("usage: split.mjs <propose|check|apply [--dry-run]> [--root <dir>]");
  return 2;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exit(main());
}
