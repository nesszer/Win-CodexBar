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
/** Allowed group and member names: lowercase, digits, '-' and '_'. */
export const GROUP_NAME = /^[a-z][a-z0-9_-]*$/;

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
  ["fetch_context_builder", /\bfetch_context_builder\b/],
  ["instantiate_provider", /\binstantiate_provider\b/],
  ["build_fetch_context", /\bbuild_fetch_context\b/],
  ["manual_cookie_fails_closed", /\bmanual_cookie_fails_closed\b/],
  ["provider_cookie_domain", /\bprovider_cookie_domain\b/],
  ["token_account_session_is_passive", /\btoken_account_session_is_passive\b/],
  ["test_browser_cookie", /\btest_browser_cookie\b/],
  ["cost_cli_extensions", /\bcost_cli_extensions?\b/],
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

/**
 * `pub mod <name>;` members declared directly inside a group crate's
 * top-level `pub mod providers { ... }`. Comments, literals and the contents
 * of nested blocks declare no members, and neither do macro arguments:
 * a declaration only a macro expansion would produce is not a member.
 */
export function groupCrateMembers(libText) {
  const code = blankNonCode(libText);
  const topLevel = blankDelimited(code);
  const block = topLevel.match(/\bpub\s+mod\s+providers\s*\{/);
  if (!block) return [];
  const start = block.index + block[0].length;
  const end = topLevel.indexOf("}", start);
  if (end < 0) return [];
  const body = blankDelimited(code.slice(start, end));
  return [...body.matchAll(/\bpub\s+mod\s+([A-Za-z_]\w*)\s*;/g)].map((m) => m[1]);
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

/** Provider source roots: the facade plus every group crate's providers dir. */
function providerRoots(root) {
  const roots = [path.join(root, PROVIDERS_REL)];
  const base = path.join(root, GROUPS_REL);
  if (fs.existsSync(base)) {
    for (const ent of fs.readdirSync(base, { withFileTypes: true }).sort((a, b) =>
      a.name.localeCompare(b.name),
    )) {
      if (!ent.isDirectory()) continue;
      const dir = path.join(base, ent.name, "src", "providers");
      if (fs.existsSync(dir)) roots.push(dir);
    }
  }
  return roots;
}

/** Resolve a provider/satellite name to its .rs files in the current layout. */
export function moduleFiles(root, name) {
  const bases = providerRoots(root);
  for (const base of bases) {
    const dir = path.join(base, name);
    const modFile = path.join(dir, "mod.rs");
    const file = path.join(base, `${name}.rs`);
    if (fs.existsSync(modFile)) return collectRs(dir);
    if (fs.existsSync(file) && fs.statSync(file).isFile()) {
      // A single-file module can still own a companion directory
      // (pi.rs + pi/cost_cli.rs); its files count toward the module.
      const extra =
        fs.existsSync(dir) && fs.statSync(dir).isDirectory() ? collectRs(dir) : [];
      return [file, ...extra].sort();
    }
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
 * End index of the Rust comment starting at `i`, or `i` when none starts
 * there. Block comments nest; a line comment ends before its newline.
 */
function commentEnd(text, i) {
  if (text.startsWith("//", i)) {
    const at = text.indexOf("\n", i);
    return at < 0 ? text.length : at;
  }
  if (!text.startsWith("/*", i)) return i;
  let depth = 0;
  for (let j = i; j < text.length; j++) {
    const two = text.slice(j, j + 2);
    if (two === "/*") depth++;
    else if (two === "*/") depth--;
    else continue;
    j++;
    if (depth === 0) return j + 1;
  }
  return text.length;
}

// A Rust raw string, string or character literal. Lifetimes do not match.
const LITERAL_RE =
  /[bc]?r(#*)"[\s\S]*?"\1|[bc]?"[^"\\]*(?:\\[\s\S][^"\\]*)*"|b?'(?:\\[^\n][^'\n]*|[^'\\\n])'/uy;

/** End index of the Rust literal starting at `i`, or `i` when none does. */
function literalEnd(text, i) {
  LITERAL_RE.lastIndex = i;
  return LITERAL_RE.test(text) ? LITERAL_RE.lastIndex : i;
}

/**
 * Replace comments and literals with spaces, keeping every other character's
 * index. Literals are skipped whole, so a `/*` inside one opens no comment.
 */
function blankNonCode(text) {
  let out = "";
  for (let i = 0; i < text.length; ) {
    const end = Math.max(commentEnd(text, i), literalEnd(text, i));
    if (end > i) out += " ".repeat(end - i);
    else out += text[i];
    i = Math.max(end, i + 1);
  }
  return out;
}

/**
 * Replace everything inside braces, parentheses or brackets with spaces,
 * keeping the outermost delimiters and every other character's index.
 * Macro arguments are delimited too, so a declaration a macro would expand
 * to is not a direct declaration here. Attributes and `pub use` lists sit
 * inside delimiters as well; masking them leaves the `pub mod <name>;`
 * they decorate or sit beside visible. `code` must come from `blankNonCode`.
 */
function blankDelimited(code) {
  let out = "";
  let depth = 0;
  for (const c of code) {
    if ("})]".includes(c) && depth > 0) depth--;
    out += depth > 0 ? " ".repeat(c.length) : c;
    if ("{([".includes(c)) depth++;
  }
  return out;
}

/**
 * Yield `{prefix, body}` for every `re` match ending at an opening brace.
 * `re` must consume through the `{`; the body runs to the brace that
 * balances it, so nested imports like `{a::{X, Y}, b}` stay whole.
 */
function* braceBodies(text, re) {
  for (const m of text.matchAll(re)) {
    const open = m.index + m[0].length - 1;
    let depth = 0;
    let body = "";
    for (let i = open; i < text.length; i++) {
      const end = commentEnd(text, i);
      if (end > i) {
        i = end - 1;
        body += " ";
        continue;
      }
      const c = text[i];
      if (c === "{") depth++;
      else if (c === "}") {
        depth--;
        if (depth === 0) {
          yield { prefix: m[1] ?? "", body: body.slice(1) };
          break;
        }
      }
      body += c;
    }
  }
}

/**
 * Leading module identifiers of a braced import list. Each top-level comma
 * part contributes its first identifier, so `claude::Usage` links `claude`
 * and `{a::{X, Y}, b}` links `a` and `b`.
 */
function topLevelImportIdents(body) {
  const out = [];
  let depth = 0;
  let cur = "";
  const flush = () => {
    const m = cur.trim().match(/^[A-Za-z_]\w*/);
    if (m) out.push(m[0]);
    cur = "";
  };
  for (const ch of body) {
    if (ch === "{") depth++;
    else if (ch === "}") depth--;
    if (ch === "," && depth === 0) flush();
    else cur += ch;
  }
  flush();
  return out;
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
  const facadeSignals = new Map(); // name -> Set(signal)
  const markFacade = (name, signal) => {
    let set = facadeSignals.get(name);
    if (!set) facadeSignals.set(name, (set = new Set()));
    set.add(signal);
  };
  const providersRoot = path.join(root, PROVIDERS_REL);
  const roots = providerRoots(root);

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

    for (const [signal, re] of FACADE_RES) {
      if (re.test(blob)) markFacade(name, signal);
    }

    const targets = new Set();
    for (const f of files) {
      const text = readText(f);
      const rootFor = roots.find((r) => f.startsWith(r + path.sep));
      const segs = moduleSegments(f, rootFor || providersRoot);
      for (const m of text.matchAll(/crate::providers::([A-Za-z_]\w*)/g)) {
        targets.add(m[1]);
      }
      for (const { body } of braceBodies(text, /crate::providers::\{/g)) {
        for (const id of topLevelImportIdents(body)) targets.add(id);
      }
      for (const m of text.matchAll(/((?:super::)+)([A-Za-z_]\w*)/g)) {
        const n = (m[1].match(/super::/g) || []).length;
        if (n === segs.length - 1) targets.add(m[2]);
      }
      for (const { prefix, body } of braceBodies(text, /((?:super::)+)\{/g)) {
        const n = (prefix.match(/super::/g) || []).length;
        if (n === segs.length - 1) {
          for (const id of topLevelImportIdents(body)) targets.add(id);
        }
      }
    }
    for (const t of FACADE_MODULES) {
      if (targets.has(t)) markFacade(name, t);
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

  // A linked unit too big for any group crate stays in the facade: no bin
  // accepts it, and check would reject the config propose just wrote.
  // Single-provider units are exempt from the cap and keep their crate.
  const warnings = [];
  const placeable = [];
  for (const u of candidates) {
    if (u.providers.size > 1 && u.weight > MAX_GROUP_LINES) {
      const names = [...u.providers].sort().join(", ");
      warnings.push(
        `linked unit (${names}) is ${u.weight} lines > ${MAX_GROUP_LINES}; keeping it in the facade`,
      );
      for (const p of u.providers) facade.add(p);
    } else {
      placeable.push(u);
    }
  }

  // Singleton groups first.
  const groups = {};
  const placed = new Set();
  for (const name of SINGLETON_GROUPS) {
    const unit = placeable.find((u) => u.providers.has(name));
    if (!unit || placed.has(unit)) continue;
    groups[name] = [...unit.providers, ...unit.satellites].sort();
    placed.add(unit);
  }

  // Greedy balance, largest unit first; ties by smallest member name.
  const rest = placeable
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
    warnings,
  };
}

export function propose(root, { write = true } = {}) {
  const result = computeGroups(root);
  const file = path.join(root, GROUPS_JSON_REL);
  const text =
    JSON.stringify({ groups: result.groups, facade: result.facade }, null, 2) + "\n";
  if (write) {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
  }
  for (const w of result.warnings) console.error(`propose: warning: ${w}`);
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

/**
 * Placement problems for a groups config against a scanned tree: split links,
 * split forced pairs, group size cap and facade-only signals. `sizeGroups`
 * limits the size-cap check to the groups a run touches.
 */
function placementProblems(scan, groups, facadeList, sizeGroups = Object.keys(groups)) {
  const problems = [];
  const { providers, satellites, info, links, facadeSignals } = scan;
  // Location of a name: its group key, "facade", or null when unlisted.
  // Unlisted satellites count as facade (they stay in rust/providers).
  const loc = new Map();
  for (const [g, members] of Object.entries(groups)) {
    for (const m of members) {
      if (!loc.has(m)) loc.set(m, g);
    }
  }
  for (const f of facadeList) {
    if (!loc.has(f)) loc.set(f, "facade");
  }
  const locationOf = (name) => {
    if (loc.has(name)) return loc.get(name);
    if (satellites.has(name)) return "facade";
    if (providers.has(name)) return null;
    return "facade";
  };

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
    if (!sizeGroups.includes(g)) continue;
    const providerCount = members.filter((m) => providers.has(m)).length;
    const total = members.reduce((sum, m) => sum + (info.get(m)?.lines ?? 0), 0);
    if (providerCount > 1 && total > MAX_GROUP_LINES) {
      problems.push(
        `group '${g}' has ${providerCount} providers and ${total} lines (> ${MAX_GROUP_LINES})`,
      );
    }
  }

  // (e) grouped members must not reference facade-only symbols: a group
  // crate cannot see rust/providers, so such a member can only live in the
  // facade (propose locks these automatically; this catches hand edits).
  for (const [name, signals] of [...facadeSignals.entries()].sort()) {
    const l = locationOf(name);
    if (l === null || l === "facade") continue;
    for (const s of [...signals].sort()) {
      problems.push(
        `member '${name}' references facade-only symbol '${s}' but is in group '${l}'`,
      );
    }
  }
  return problems;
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
  for (const g of Object.keys(groups)) {
    if (g === "facade") {
      problems.push("group name 'facade' is reserved for the facade crate");
    }
    if (!GROUP_NAME.test(g)) problems.push(`group name '${g}' must match ${GROUP_NAME}`);
  }

  const scan = scanTree(root);
  const { providers, satellites, names } = scan;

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

  problems.push(...placementProblems(scan, groups, facadeList));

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

/** Body span (after the header line) of a `[name]` TOML section, or null. */
function tomlSectionSpan(text, name) {
  const re = new RegExp(`^\\[${escapeRe(name)}\\][ \\t]*$`, "m");
  const m = text.match(re);
  if (!m) return null;
  const start = m.index + m[0].length;
  const next = text.slice(start).search(/^\[/m);
  const end = next === -1 ? text.length : start + next;
  return { start, end };
}

/** Blank TOML comments while preserving string literals and text length. */
function blankTomlComments(text) {
  return text.replace(/("(?:[^"\\\n]|\\.)*"|'[^'\n]*')|#[^\n]*/g, (m, str) =>
    str ?? " ".repeat(m.length),
  );
}

/** Append `refs` (bare `a/b` feature refs) to a TOML inline/multiline array body. */
function extendTomlArray(inner, refs) {
  const quoted = refs.map((r) => `"${r}"`);
  if (!inner.includes("\n")) {
    const trailing = inner.match(/\s*$/)[0];
    let b = inner.slice(0, inner.length - trailing.length);
    const hasItems = b.trim().length > 0;
    if (hasItems && !b.trimEnd().endsWith(",")) b += ",";
    if (hasItems) b += " ";
    return b + quoted.join(", ") + trailing;
  }
  const end = blankTomlComments(inner).trimEnd().length;
  const sep = end > 0 && inner[end - 1] !== "," ? "," : "";
  const withSep = inner.slice(0, end) + sep + inner.slice(end);
  const nl = inner.lastIndexOf("\n");
  const tail = inner.slice(nl + 1);
  if (/\S/.test(tail)) {
    // The closing bracket shares the last item's line; append inline.
    const trailWs = inner.match(/[ \t]*$/)[0];
    const b = withSep.replace(/[ \t]*$/, "");
    return b + " " + quoted.join(", ") + trailWs;
  }
  const h = withSep.slice(0, withSep.lastIndexOf("\n"));
  const indentM = inner.match(/\n([ \t]*)"/);
  const indent = indentM ? indentM[1] : "    ";
  return (
    h +
    "\n" +
    quoted.map((q) => `${indent}${q},`).join("\n") +
    "\n" +
    tail
  );
}

/**
 * Ensure `feature = [...]` inside a TOML features-section body lists every
 * ref. With `create`, a missing feature line is appended; without it the
 * body is returned unchanged.
 */
function ensureFeatureRefs(body, feature, refs, { create = false } = {}) {
  const re = new RegExp(`(^|\\n)([ \\t]*${escapeRe(feature)}[ \\t]*=[ \\t]*)\\[`, "m");
  const code = blankTomlComments(body);
  const m = code.match(re);
  if (!m) {
    if (!create) return body;
    const line = `${feature} = [${refs.map((r) => `"${r}"`).join(", ")}]`;
    return body.replace(/\s*$/, "\n") + line + "\n";
  }
  const open = m.index + m[0].length - 1;
  const close = code.indexOf("]", open);
  if (close === -1) return body;
  const inner = body.slice(open + 1, close);
  const missing = refs.filter((r) => !code.slice(open + 1, close).includes(`"${r}"`));
  if (missing.length === 0) return body;
  return body.slice(0, open + 1) + extendTomlArray(inner, missing) + body.slice(close);
}

/** Drop dep lines that point at sibling group crates (`codexbar-providers-*`). */
function stripGroupDeps(section) {
  return section
    .split("\n")
    .filter((l) => !/^\s*codexbar-providers-[\w-]+(\s*=|\.)/.test(l))
    .join("\n");
}

/** Drop `"codexbar-providers-<g>/..."` feature refs from a features body. */
function stripGroupFeatureRefs(body) {
  return body
    .split("\n")
    .filter((l) => !/^\s*"codexbar-providers-[^"]*",?\s*$/.test(l))
    .join("\n")
    .replace(/,\s*"codexbar-providers-[^"]*"/g, "")
    .replace(/"codexbar-providers-[^"]*"[ \t]*,/g, "")
    .replace(/"codexbar-providers-[^"]*"/g, "");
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

  // [features]: as the claude crate has them; else copy the providers list.
  // Group crates depend on codexbar-base directly, so `codexbar-base/...`
  // refs stay valid; test-support must also enable the kit's seam (the 8a
  // claude crate shape).
  let features;
  if (claude && claude.has("features")) {
    features = sectionText(claude, "features");
  } else {
    // providers/Cargo.toml gains `codexbar-providers-<g>/...` refs when apply
    // wires the group crates in; a group crate must never reference its
    // siblings, and stripping keeps reruns byte-identical.
    features = stripGroupFeatureRefs(sectionText(prov, "features"));
  }
  features = ensureFeatureRefs(
    features,
    "test-support",
    ["codexbar-base/test-support", "codexbar-provider-kit/test-support"],
    { create: true },
  );

  // [dependencies] and friends: copied in full from rust/providers/Cargo.toml,
  // relative paths gain one ".." (group crates sit one level deeper), sibling
  // group-crate deps are dropped, plus the kit.
  const fixPaths = (section) =>
    section
      .split("\n")
      .map((l) =>
        l.replace(
          /path\s*=\s*"\.\.(\/[^"]*)?"/,
          (m, sub) => `path = "../..${sub || ""}"`,
        ),
      )
      .join("\n");

  let deps = stripGroupDeps(fixPaths(sectionText(prov, "dependencies")));
  if (!/codexbar-provider-kit\s*=/.test(deps)) {
    deps = deps.replace(
      /(codexbar-base\s*=\s*\{[^\n]*\})/,
      `$1\ncodexbar-provider-kit = { path = "../../provider-kit" }`,
    );
  }

  const targetDeps = stripGroupDeps(
    fixPaths(sectionText(prov, "target.'cfg(windows)'.dependencies")),
  );
  let devDeps = stripGroupDeps(fixPaths(sectionText(prov, "dev-dependencies")));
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

/**
 * `pub use <member>::...;` lines from the facade providers/mod.rs, keyed by
 * member. Group crates re-emit them inside `pub mod providers` so paths like
 * `crate::providers::<Type>` keep resolving after the move.
 */
export function collectMemberUseLines(root, members) {
  const file = path.join(root, PROVIDERS_REL, "mod.rs");
  const text = readText(file);
  const set = new Set(members);
  const out = new Map();
  for (const m of text.matchAll(/pub use ([A-Za-z_]\w*)::([^;]*);/g)) {
    if (!set.has(m[1])) continue;
    const line = `pub use ${m[1]}::${m[2].replace(/\s+/g, " ").trim()};`;
    if (!out.has(m[1])) out.set(m[1], []);
    out.get(m[1]).push(line);
  }
  return out;
}

/** Generate a group crate src/lib.rs. */
export function generateLibRs(root, members, reexports = new Map()) {
  const libFile = path.join(root, "rust", "providers", "src", "lib.rs");
  const header = fs
    .readFileSync(libFile, "utf8")
    .split("\n")
    .filter((l) => /^\s*(\/\/!|\/\/\/|#!\[)/.test(l))
    .join("\n");
  const sorted = [...members].sort();
  const mods = sorted.map((m) => `    pub mod ${m};`).join("\n");
  const uses = sorted.flatMap((m) =>
    (reexports.get(m) ?? []).map((u) => `    ${u}`),
  );
  return (
    `${header ? header + "\n\n" : ""}use codexbar_base::*;\n\n` +
    `pub mod providers {\n` +
    `    #![allow(\n` +
    `        dead_code,\n` +
    `        reason = "provider traits and helpers are shared across modules; not all are consumed in every build"\n` +
    `    )]\n\n` +
    `    pub use codexbar_provider_kit::providers::*;\n` +
    `${mods}\n` +
    (uses.length > 0 ? `${uses.join("\n")}\n` : "") +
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
  const gnames = Object.keys(groups).sort();
  const libOf = (g) => `codexbar_providers_${g.replace(/-/g, "_")}`;
  const wanted = gnames.map((g) => {
    const lib = libOf(g);
    const members = [...new Set(groups[g])].sort().join(", ");
    return `pub use ${lib}::providers::{${members}};`;
  });
  // Match whole group re-export statements (cargo fmt may wrap them over
  // several lines) and compare their member sets to the wanted ones. Comments
  // and literals are blanked first, so neither can hide or fake a statement.
  const stmtRe = new RegExp(
    `^[ \\t]*pub use (${gnames.map(libOf).map(escapeRe).join("|")})::providers::([^;]*);[ \\t]*\\r?(?:\\n|$)`,
    "gm",
  );
  const text = lines.join("\n");
  const found = new Map();
  const stmts = [...blankNonCode(text).matchAll(stmtRe)];
  for (const m of stmts) {
    const lib = m[1];
    if (!found.has(lib)) found.set(lib, new Set());
    for (const n of m[2].split(/[{},\s]+/).filter(Boolean)) found.get(lib).add(n);
  }
  const same = gnames.every((g) => {
    const got = [...(found.get(libOf(g)) ?? [])].sort().join();
    const want = [...new Set(groups[g])].sort().join();
    return got === want;
  });
  if (same) return lines;

  let rest = "";
  let from = 0;
  for (const m of stmts) {
    rest += text.slice(from, m.index);
    from = m.index + m[0].length;
  }
  const out = (rest + text.slice(from)).split("\n");
  const anchor = out.findIndex((l) => l.includes("Re-export provider implementations"));
  const insertAt = anchor >= 0 ? anchor + 1 : out.length;
  // Skip a blank line right after the comment so re-exports sit tight.
  let at = insertAt;
  while (at < out.length && out[at].trim() === "") at++;
  out.splice(at, 0, ...wanted);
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
  const re = /('ci-tests-a'\s*\{\s*@\()([^)]*)(\)\s*\})/;
  const m = text.match(re);
  if (!m) {
    actions.push({ kind: "error", path: file, content: "ci-tests-a arm not found" });
    return;
  }
  // Another package (e.g. codexbar-desktop-gpui) may sit after the group
  // list; leave the arm alone when every facade and group crate is listed.
  const listed = [...m[2].matchAll(/"([A-Za-z0-9_-]+)"/g)]
    .map((x) => x[1])
    .filter((p) => p === "codexbar-providers" || p.startsWith("codexbar-providers-"));
  const want = ["codexbar-providers", ...Object.keys(groups).map((g) => `codexbar-providers-${g}`)];
  if (listed.sort().join() === want.sort().join()) return;
  // Keep the arm's other packages (e.g. codexbar-provider-kit); only the
  // facade and group crates are regenerated.
  const kept = [...m[2].matchAll(/"([A-Za-z0-9_-]+)"/g)]
    .map((x) => x[1])
    .filter((p) => p !== "-p" && p !== "codexbar-providers" && !p.startsWith("codexbar-providers-"));
  const pkgs = [...new Set(kept)]
    .concat(["codexbar-providers"], Object.keys(groups).sort().map((g) => `codexbar-providers-${g}`))
    .map((p) => `"-p", "${p}"`)
    .join(", ");
  m[2] = m[3];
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

/**
 * Declare each group crate in rust/providers/Cargo.toml: a
 * `codexbar-providers-<g> = { path = "../provider-groups/<g>" }` dependency
 * and `ts`/`test-support` feature forwarding, matching the 8a claude entry.
 */
function updateProvidersCargoToml(root, groups, dryRun, actions) {
  const file = path.join(root, "rust", "providers", "Cargo.toml");
  if (!fs.existsSync(file)) return;
  const gnames = Object.keys(groups).sort();
  if (gnames.length === 0) return;
  let text = readText(file);
  const orig = text;

  const depSpan = tomlSectionSpan(text, "dependencies");
  if (depSpan) {
    const sec = text.slice(depSpan.start, depSpan.end);
    const missing = gnames.filter(
      (g) =>
        !new RegExp(`^\\s*codexbar-providers-${escapeRe(g)}\\s*=`, "m").test(sec),
    );
    if (missing.length > 0) {
      const lines = missing.map(
        (g) => `codexbar-providers-${g} = { path = "../provider-groups/${g}" }`,
      );
      // Anchor after the codexbar-provider-kit dep (8a layout), else after
      // codexbar-base, else at the section end.
      let next = null;
      for (const anchorRe of [
        /^codexbar-provider-kit\s*=.*$/m,
        /^codexbar-base\s*=.*$/m,
      ]) {
        const am = sec.match(anchorRe);
        if (am) {
          const at = sec.indexOf(am[0]) + am[0].length;
          next = sec.slice(0, at) + "\n" + lines.join("\n") + sec.slice(at);
          break;
        }
      }
      if (next === null) {
        next = sec.replace(/\s*$/, "") + "\n" + lines.join("\n") + "\n";
      }
      text = text.slice(0, depSpan.start) + next + text.slice(depSpan.end);
    }
  }

  const featSpan = tomlSectionSpan(text, "features");
  if (featSpan) {
    let sec = text.slice(featSpan.start, featSpan.end);
    for (const f of ["ts", "test-support"]) {
      sec = ensureFeatureRefs(
        sec,
        f,
        gnames.map((g) => `codexbar-providers-${g}/${f}`),
      );
    }
    text = text.slice(0, featSpan.start) + sec + text.slice(featSpan.end);
  }

  if (text !== orig) {
    actions.push({ kind: "write", path: file, content: text });
    if (!dryRun) fs.writeFileSync(file, text);
  }
}

/** Add group Cargo.toml checksums to every CircleCI target-cache key line. */
function updateCircleCi(root, groups, dryRun, actions) {
  const file = path.join(root, ".circleci", "config.yml");
  if (!fs.existsSync(file)) return;
  const text = readText(file);
  const lines = text.split("\n");
  const gnames = Object.keys(groups).sort();
  let changed = false;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const found = [
      ...line.matchAll(/-\{\{ checksum "rust\/provider-groups\/[^"\/]+\/Cargo\.toml" \}\}/g),
    ];
    if (found.length === 0) continue;
    const missing = gnames.filter(
      (g) => !line.includes(`rust/provider-groups/${g}/Cargo.toml`),
    );
    if (missing.length === 0) continue;
    const last = found[found.length - 1];
    const at = last.index + last[0].length;
    const ins = missing
      .map((g) => `-{{ checksum "rust/provider-groups/${g}/Cargo.toml" }}`)
      .join("");
    lines[i] = line.slice(0, at) + ins + line.slice(at);
    changed = true;
  }
  if (!changed) return;
  const next = lines.join("\n");
  actions.push({ kind: "write", path: file, content: next });
  if (!dryRun) fs.writeFileSync(file, next);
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

  // -z keeps paths verbatim; without it git quotes non-ASCII paths, so they
  // would neither end in `.rs` nor name the real file.
  const gitLsFiles = (...args) =>
    git(["ls-files", "-z", ...args]).toString().split("\0").filter(Boolean);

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

  // Phase 1: resolve and validate every member of every group before any
  // write or git mv. One bad member must leave the tree untouched.
  const plan = { moves: [], rewrites: [], errors: [] };
  const plannedSrc = new Set();
  const planMove = (srcAbs, dstAbs) => {
    const srcRel = path.relative(root, srcAbs);
    const dstRel = path.relative(root, dstAbs);
    if (plannedSrc.has(srcRel)) return;
    plannedSrc.add(srcRel);
    plan.moves.push({ src: srcRel, dst: dstRel });
  };
  // Moved providers become cross-crate visible to the facade (dispatch.rs
  // reads e.g. pi::cost_cli::PI_COST_CLI), so pub(crate) widens to pub.
  const planRewrites = (pairs) => {
    for (const [srcAbs, dstAbs] of pairs) {
      const text = readText(srcAbs);
      const next = text.replace(/pub\s*\(\s*crate\s*\)/g, "pub");
      if (next !== text) {
        plan.rewrites.push({
          dst: path.relative(root, dstAbs),
          content: next,
        });
      }
    }
  };
  const rsPairs = (srcBase, dstBase) =>
    collectRs(srcBase).map((f) => [
      f,
      path.join(dstBase, path.relative(srcBase, f)),
    ]);

  // Group keys become directory and crate names; reject anything that is
  // not a plain lowercase name so groups.json can't write outside
  // rust/provider-groups/<g>.
  for (const group of Object.keys(groups)) {
    if (group === "facade") {
      plan.errors.push({
        path: GROUPS_REL,
        content: "group name 'facade' is reserved for the facade crate",
      });
    }
    if (!GROUP_NAME.test(group)) {
      plan.errors.push({
        path: GROUPS_REL,
        content: `group name '${group}' must match ${GROUP_NAME}`,
      });
    }
  }
  for (const m of Object.values(groups).flat()) {
    if (typeof m !== "string" || !GROUP_NAME.test(m)) {
      plan.errors.push({ path: GROUPS_REL, content: `member name '${m}' must match ${GROUP_NAME}` });
    }
  }

  const memberGroup = new Map();
  for (const group of Object.keys(groups).sort()) {
    if (!GROUP_NAME.test(group)) continue;
    const members = [...new Set(groups[group])].sort();
    const provDir = path.join(GROUPS_REL, group, "src", "providers");
    const libPath = path.join(root, GROUPS_REL, group, "src", "lib.rs");
    const declared = new Set(
      fs.existsSync(libPath) ? groupCrateMembers(readText(libPath)) : [],
    );
    for (const m of members) {
      if (memberGroup.has(m) && memberGroup.get(m) !== group) {
        plan.errors.push({
          path: path.join(PROVIDERS_REL, m),
          content: `member '${m}' is listed in both group '${memberGroup.get(m)}' and '${group}'`,
        });
        continue;
      }
      memberGroup.set(m, group);
      if (NEVER_GROUP.has(m)) {
        plan.errors.push({
          path: path.join(PROVIDERS_REL, m),
          content: `member '${m}' of group '${group}' is a facade module that never moves`,
        });
        continue;
      }
      const dstDir = path.join(root, provDir, m);
      const dstFile = path.join(root, provDir, `${m}.rs`);
      const inGroupDir =
        fs.existsSync(dstDir) && fs.statSync(dstDir).isDirectory();
      const inGroupFile = fs.existsSync(dstFile);

      const srcDir = path.join(root, PROVIDERS_REL, m);
      const srcFile = path.join(root, PROVIDERS_REL, `${m}.rs`);
      const srcIsDir =
        fs.existsSync(srcDir) && fs.statSync(srcDir).isDirectory();
      const hasMod = srcIsDir && fs.existsSync(path.join(srcDir, "mod.rs"));
      const hasFile = fs.existsSync(srcFile) && fs.statSync(srcFile).isFile();

      if (hasMod) {
        if (!inGroupDir) {
          planMove(srcDir, dstDir);
          planRewrites(rsPairs(srcDir, dstDir));
        }
      } else if (hasFile) {
        if (!inGroupFile) {
          planMove(srcFile, dstFile);
          planRewrites([[srcFile, dstFile]]);
        }
        // A single-file provider can own a companion directory
        // (pi.rs + pi/cost_cli.rs); it moves and rewrites with it. Planned
        // independently so a rerun after a partial apply still picks it up.
        if (srcIsDir && !inGroupDir) {
          planMove(srcDir, dstDir);
          planRewrites(rsPairs(srcDir, dstDir));
        }
      } else if (srcIsDir) {
        if (!inGroupDir) {
          planMove(srcDir, dstDir);
          planRewrites(rsPairs(srcDir, dstDir));
        }
      } else if (!inGroupDir && !inGroupFile) {
        plan.errors.push({
          path: srcDir,
          content: `member '${m}' of group '${group}' not found under ${PROVIDERS_REL}`,
        });
        continue;
      }
      // Otherwise the member is already fully applied; nothing to move.

      // A member in the group folder but not declared yet was moved by an
      // apply that stopped early; declared members keep their own pub(crate)
      // items.
      if (!declared.has(m)) {
        if (inGroupDir) planRewrites(rsPairs(dstDir, dstDir));
        if (inGroupFile) planRewrites([[dstFile, dstFile]]);
      }

      // Fixtures move independently so a rerun after a partial apply still
      // picks them up.
      const fixDir = path.join(root, PROVIDERS_REL, "fixtures", m);
      const fixDst = path.join(root, provDir, "fixtures", m);
      if (fs.existsSync(fixDir) && !fs.existsSync(fixDst)) {
        planMove(fixDir, fixDst);
      }
    }
  }

  if (plan.errors.length === 0) {
    const receiving = [...new Set(plan.moves.map((mv) => mv.dst.split(path.sep)[2]))];
    for (const content of placementProblems(
      scanTree(root),
      groups,
      Array.isArray(data.facade) ? data.facade : [],
      receiving,
    )) {
      plan.errors.push({ path: GROUPS_JSON_REL, content });
    }
  }
  // Refuse untracked sources and bad anchors in preflight so a failure cannot
  // leave the tree half-moved.
  for (const mv of plan.moves) {
    // git mv carries untracked files in a directory along but never stages
    // them, so a commit would miss them.
    const untracked = gitLsFiles("--others", "--exclude-standard", "--", mv.src);
    // Ignored sources are left behind the same way; other ignored files
    // (build output, OS metadata) may stay.
    untracked.push(
      ...gitLsFiles("--others", "--ignored", "--exclude-standard", "--", mv.src).filter(
        (p) => p.endsWith(".rs"),
      ),
    );
    if (untracked.length === 0 && gitLsFiles("--", mv.src).length === 0) {
      untracked.push(mv.src);
    }
    for (const p of untracked) {
      plan.errors.push({
        path: p,
        content: `'${p}' is not tracked by git; git add it first`,
      });
    }
  }
  const dry = [];
  updateRootCargo(root, groups, true, dry);
  updateLocalCheck(root, groups, true, dry);
  for (const a of dry) {
    if (a.kind === "error") plan.errors.push({ path: a.path, content: a.content });
  }

  if (plan.errors.length > 0) {
    for (const e of plan.errors) {
      actions.push({ kind: "error", path: e.path, content: e.content });
    }
    for (const a of actions) {
      if (a.kind === "error") console.error(`apply: ${a.content} (${a.path})`);
    }
    return 1;
  }

  // Phase 2: execute the validated plan.
  for (const mv of plan.moves) doMv(mv.src, mv.dst);
  for (const rw of plan.rewrites) {
    writeFile(path.join(root, rw.dst), rw.content);
  }

  for (const group of Object.keys(groups).sort()) {
    const members = [...new Set(groups[group])].sort();
    const crateDir = path.join(root, GROUPS_REL, group);
    // A group crate that already declares every member (e.g. 8a's claude
    // crate) is hand-kept: leave its Cargo.toml and lib.rs alone.
    const existingLib = path.join(crateDir, "src", "lib.rs");
    if (fs.existsSync(existingLib)) {
      const declared = new Set(groupCrateMembers(readText(existingLib)));
      if (members.every((m) => declared.has(m))) continue;
    }
    writeFile(
      path.join(crateDir, "Cargo.toml"),
      generateCargoToml(root, group, providersToml, claudeToml),
    );
    writeFile(
      path.join(crateDir, "src", "lib.rs"),
      generateLibRs(root, members, collectMemberUseLines(root, members)),
    );
  }

  updateFacadeMod(root, groups, dryRun, actions);
  updateRootCargo(root, groups, dryRun, actions);
  updateLocalCheck(root, groups, dryRun, actions);
  updatePrecheckClippy(root, groups, dryRun, actions);
  updateProvidersCargoToml(root, groups, dryRun, actions);
  updateCircleCi(root, groups, dryRun, actions);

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
