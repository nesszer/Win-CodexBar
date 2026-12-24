// Tests for split.mjs: builds a tiny fake repo per case and drives the CLI.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { groupCrateMembers, scanTree } from "./split.mjs";

const SPLIT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "split.mjs",
);

const PAD = (n, tag = "filler") =>
  Array.from({ length: n }, (_, i) => `// ${tag} ${i}`).join("\n") + "\n";

function providerDir(name, lines, extra = "") {
  return {
    [`rust/providers/src/providers/${name}/mod.rs`]:
      `pub struct ${name[0].toUpperCase()}${name.slice(1)}Provider;\n${extra}${PAD(lines, name)}`,
  };
}

/** Build a fake repo. Providers: linkeda<->linkedb (linked), big, mid
 *  (fetch_context_builder -> facade), s1, solo (single-file). Satellite
 *  sharedmod is consumed only by linkeda. chart/dispatch/fetch_context_builder/
 *  format are never-group modules. */
function makeRepo({ withKit = true, withClaudeTemplate = true } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "split-fake-"));
  const w = (rel, content) => {
    const f = path.join(root, rel);
    fs.mkdirSync(path.dirname(f), { recursive: true });
    fs.writeFileSync(f, content);
  };

  // rust/providers/src/lib.rs — crate doc header copied into group lib.rs files.
  w(
    "rust/providers/src/lib.rs",
    "//! Fake provider crate.\n//! Second doc line.\n\nuse codexbar_base::*;\n\npub mod providers;\n",
  );

  // providers/mod.rs
  w(
    "rust/providers/src/providers/mod.rs",
    `//! Fake providers module.\n\npub mod big;\npub mod chart;\npub mod dispatch;\npub mod fetch_context_builder;\npub mod format;\npub mod linkeda;\npub mod linkedb;\npub mod mid;\npub mod sharedmod;\npub mod s1;\npub mod solo;\n\n// Re-export provider implementations\npub use big::BigProvider;\npub use dispatch::instantiate as instantiate_provider;\npub use fetch_context_builder::build_fetch_context;\npub use linkeda::LinkedaProvider;\npub use linkedb::LinkedbProvider;\npub use mid::MidProvider;\npub use s1::S1Provider;\npub use solo::SoloProvider;\n`,
  );

  const files = {
    ...providerDir("big", 9000),
    ...providerDir("linkeda", 6000,
      "use crate::providers::linkedb::LinkedbProvider;\nuse crate::providers::sharedmod::SharedThing;\n"),
    ...providerDir("linkedb", 6000),
    ...providerDir("mid", 5000, "let _ = crate::providers::build_fetch_context;\n"),
    ...providerDir("s1", 2000),
    ...providerDir("sharedmod", 500, "pub struct SharedThing;\n"),
    "rust/providers/src/providers/solo.rs":
      `pub struct SoloProvider;\n${PAD(1500, "solo")}`,
    "rust/providers/src/providers/chart.rs": `pub fn chart() {}\n${PAD(50, "chart")}`,
    "rust/providers/src/providers/dispatch.rs": `pub fn instantiate() {}\n${PAD(50, "dispatch")}`,
    "rust/providers/src/providers/fetch_context_builder.rs":
      `pub fn build_fetch_context() {}\n${PAD(50, "fcb")}`,
    "rust/providers/src/providers/format.rs": `pub fn fmt() {}\n${PAD(50, "fmt")}`,
    "rust/providers/src/providers/fixtures/linkeda/data.json": `{"ok": true}\n`,
  };
  for (const [rel, content] of Object.entries(files)) w(rel, content);

  // rust/providers/Cargo.toml
  w(
    "rust/providers/Cargo.toml",
    `[package]\nname = "codexbar-providers"\nversion = "0.87.0"\nedition = "2024"\n\n[lib]\nname = "codexbar_providers"\npath = "src/lib.rs"\n\n[features]\ndefault = []\nts = ["codexbar-base/ts", "dep:ts-rs"]\ntest-support = ["codexbar-base/test-support"]\n\n[dependencies]\ncodexbar-base = { path = ".." }\nserde = "1"\n\n[dev-dependencies]\ncodexbar-base = { path = "..", features = ["test-support"] }\ntempfile = "3"\n\n[target.'cfg(windows)'.dependencies]\nwinreg = "0.55"\n\n[lints]\nworkspace = true\n`,
  );

  // root Cargo.toml
  w(
    "Cargo.toml",
    `[workspace]\nmembers = [\n    "rust",\n    "rust/providers",\n]\nresolver = "2"\n`,
  );

  // scripts stubs
  w(
    "scripts/local-check.ps1",
    `$testPackages = @(switch ($Slice) {\n    'ci-tests-a' { @("-p", "codexbar-providers") }\n    'ci-tests-b' { @("-p", "codexbar-base") }\n    default { @("--workspace") }\n})\n`,
  );
  w(
    "scripts/precheck-win-clippy.sh",
    `#!/usr/bin/env bash\nexec cargo xwin clippy -p codexbar-base -p codexbar-providers -p codexbar --all-targets -- -D warnings\n`,
  );

  if (withKit) {
    w("rust/provider-kit/Cargo.toml", `[package]\nname = "codexbar-provider-kit"\nversion = "0.0.0"\nedition = "2024"\n`);
    w("rust/provider-kit/src/lib.rs", `//! kit\n`);
  }
  if (withClaudeTemplate) {
    w(
      "rust/provider-groups/claude/Cargo.toml",
      `[package]\nname = "codexbar-providers-claude"\nversion = "0.87.0"\nedition = "2024"\ndescription = "claude group crate"\n\n[lib]\nname = "codexbar_providers_claude"\npath = "src/lib.rs"\n\n[features]\ndefault = []\nts = ["codexbar-provider-kit/ts", "dep:ts-rs"]\ntest-support = ["codexbar-provider-kit/test-support"]\n\n[lints]\nworkspace = true\n`,
    );
  }

  const git = (...args) =>
    spawnSync("git", ["-C", root, ...args], { encoding: "utf8" });
  git("init", "-q");
  git("add", "-A");
  git("-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "init");
  return root;
}

function run(root, ...args) {
  return spawnSync(process.execPath, [SPLIT, ...args, "--root", root], {
    encoding: "utf8",
  });
}

/** Commit fixture files added after makeRepo's initial commit; `git mv`
 *  inside apply only works on tracked paths. */
function commitAll(root) {
  spawnSync("git", ["-C", root, "add", "-A"], { encoding: "utf8" });
  spawnSync(
    "git",
    ["-C", root, "-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "more"],
    { encoding: "utf8" },
  );
}

const readJson = (root) =>
  JSON.parse(
    fs.readFileSync(path.join(root, "rust/provider-groups/groups.json"), "utf8"),
  );

const sha256 = (buf) => createHash("sha256").update(buf).digest("hex");

// Hashes, not file bytes: a failed deepEqual on Buffers makes Node diff them
// byte by byte, which ran past 100 GB of memory.
function snapshot(root) {
  const out = new Map();
  (function walk(d) {
    for (const ent of fs.readdirSync(d, { withFileTypes: true })) {
      if (ent.name === ".git") continue;
      const f = path.join(d, ent.name);
      if (ent.isDirectory()) walk(f);
      else out.set(path.relative(root, f), sha256(fs.readFileSync(f)));
    }
  })(root);
  return out;
}

// ---------------------------------------------------------------- propose

test("propose balances groups, keeps links together, sends facade callers to facade", () => {
  const root = makeRepo();
  const r = run(root, "propose");
  assert.equal(r.status, 0, r.stderr);
  const { groups, facade } = readJson(root);

  assert.deepEqual(facade, ["mid"]);
  assert.equal(Object.keys(groups).length, 2);

  const all = Object.entries(groups).flatMap(([g, ms]) => ms.map((m) => [g, m]));
  const groupOf = (m) => all.find(([, x]) => x === m)?.[0];

  // linked pair + satellite share one group
  assert.equal(groupOf("linkeda"), groupOf("linkedb"));
  assert.equal(groupOf("linkeda"), groupOf("sharedmod"));
  // never-group modules and facade providers are in no group
  for (const n of ["chart", "dispatch", "fetch_context_builder", "format", "helpers"]) {
    assert.equal(groupOf(n), undefined, `${n} must not be grouped`);
  }
  assert.ok(!all.some(([, m]) => m === "mid"));

  // group size cap holds (single-provider exemption unused here)
  const tree = scanTree(root);
  for (const [g, members] of Object.entries(groups)) {
    const total = members.reduce((s, m) => s + (tree.info.get(m)?.lines ?? 0), 0);
    assert.ok(total <= 20000, `${g} is ${total} lines`);
  }
});

test("propose keeps a forced pair together without a detected link", () => {
  const root = makeRepo();
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace("pub mod big;", "pub mod big;\npub mod codex;\npub mod openai;")
      .replace(
        "pub use big::BigProvider;",
        "pub use big::BigProvider;\npub use codex::CodexProvider;\npub use openai::OpenaiProvider;",
      ),
  );
  for (const [rel, content] of Object.entries({
    ...providerDir("codex", 9000),
    ...providerDir("openai", 9000),
  })) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), content);
  }
  const r = run(root, "propose");
  assert.equal(r.status, 0, r.stderr);
  const { groups } = readJson(root);
  const groupOf = (m) =>
    Object.entries(groups).find(([, ms]) => ms.includes(m))?.[0];
  assert.ok(groupOf("codex"), "codex must be grouped");
  assert.equal(groupOf("codex"), groupOf("openai"));
  assert.equal(run(root, "check").status, 0);
});

test("propose is deterministic", () => {
  const root = makeRepo();
  run(root, "propose");
  const first = fs.readFileSync(
    path.join(root, "rust/provider-groups/groups.json"),
    "utf8",
  );
  run(root, "propose");
  const second = fs.readFileSync(
    path.join(root, "rust/provider-groups/groups.json"),
    "utf8",
  );
  assert.equal(first, second);
});

// ------------------------------------------------------------------ check

test("check passes on a proposed tree", () => {
  const root = makeRepo();
  run(root, "propose");
  const r = run(root, "check");
  assert.equal(r.status, 0, r.stderr);
});

test("check fails when a provider is in no group", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  for (const ms of Object.values(d.groups)) {
    const i = ms.indexOf("s1");
    if (i >= 0) ms.splice(i, 1);
  }
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const r = run(root, "check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /provider 's1' is in no group/);
});

test("check fails when a provider is in two groups", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const keys = Object.keys(d.groups);
  d.groups[keys[0]].push("s1"); // s1 already sits in one of the groups
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const r = run(root, "check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /more than one group|no group/);
});

test("check fails on a groups.json name that does not exist", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  d.groups[Object.keys(d.groups)[0]].push("ghost");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const r = run(root, "check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /ghost/);
});

test("check fails when a linked pair is split", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const keys = Object.keys(d.groups);
  const [home, other] = keys;
  const i = d.groups[home].indexOf("linkedb");
  assert.ok(i >= 0, "linkedb should share linkeda's group");
  d.groups[home].splice(i, 1);
  d.groups[other].push("linkedb");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const r = run(root, "check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /linked pair split/);
});

test("check fails when a multi-provider group exceeds 20000 lines", () => {
  const root = makeRepo();
  run(root, "propose");
  // Fatten providers sharing one group past the cap.
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const bigGroup = Object.entries(d.groups).find(([, ms]) =>
    ms.includes("big"),
  )[0];
  const append = (rel, n) =>
    fs.appendFileSync(path.join(root, rel), PAD(n, "fat"));
  append(`rust/providers/src/providers/big/mod.rs`, 12000);
  append(`rust/providers/src/providers/solo.rs`, 6000);
  append(`rust/providers/src/providers/s1/mod.rs`, 3000);
  const r = run(root, "check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, new RegExp(`group '${bigGroup}'.*20000`));
});

test("check fails when a never-group module is listed", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  d.groups[Object.keys(d.groups)[0]].push("dispatch");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const r = run(root, "check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /dispatch/);
});

// ------------------------------------------------------------------ apply

test("apply refuses without rust/provider-kit", () => {
  const root = makeRepo({ withKit: false });
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 2);
  assert.match(r.stderr, /provider-kit/);
});

test("apply --dry-run prints the plan and touches nothing", () => {
  const root = makeRepo();
  run(root, "propose");
  const before = snapshot(root);
  const r = run(root, "apply", "--dry-run");
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /mv rust\/providers\/src\/providers\/linkeda/);
  assert.match(r.stdout, /write rust\/provider-groups\/g01\/Cargo\.toml/);
  const after = snapshot(root);
  assert.deepEqual([...after.keys()].sort(), [...before.keys()].sort());
  for (const [k, v] of before) assert.deepEqual(after.get(k), v, k);
});

test("apply moves providers, writes crates, updates facade and CI lists; rerun is a no-op", () => {
  const root = makeRepo();
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);

  // provider dirs + fixtures moved into group crates
  for (const m of ["linkeda", "linkedb", "sharedmod"]) {
    assert.ok(
      fs.existsSync(
        path.join(root, `rust/provider-groups/g01/src/providers/${m}/mod.rs`),
      ),
      `${m} should be in g01`,
    );
    assert.ok(
      !fs.existsSync(path.join(root, `rust/providers/src/providers/${m}`)),
      `${m} should be gone from the facade`,
    );
  }
  for (const m of ["big", "s1"]) {
    assert.ok(
      fs.existsSync(path.join(root, `rust/provider-groups/g02/src/providers/${m}/mod.rs`)),
    );
  }
  assert.ok(
    fs.existsSync(
      path.join(root, "rust/provider-groups/g02/src/providers/solo.rs"),
    ),
    "single-file provider moves as <p>.rs",
  );
  assert.ok(
    fs.existsSync(
      path.join(root, "rust/provider-groups/g01/src/providers/fixtures/linkeda/data.json"),
    ),
    "fixtures move with the provider",
  );
  // untouched modules stay
  for (const rel of [
    "rust/providers/src/providers/mid/mod.rs",
    "rust/providers/src/providers/chart.rs",
    "rust/providers/src/providers/dispatch.rs",
    "rust/providers/src/providers/fetch_context_builder.rs",
    "rust/providers/src/providers/format.rs",
  ]) {
    assert.ok(fs.existsSync(path.join(root, rel)), `${rel} should stay`);
  }

  // generated Cargo.toml
  const toml = fs.readFileSync(
    path.join(root, "rust/provider-groups/g01/Cargo.toml"),
    "utf8",
  );
  assert.match(toml, /name = "codexbar-providers-g01"/);
  assert.match(toml, /name = "codexbar_providers_g01"/);
  assert.match(toml, /codexbar-base = \{ path = "\.\.\/\.\." \}/);
  assert.match(toml, /codexbar-provider-kit = \{ path = "\.\.\/\.\.\/provider-kit" \}/);
  assert.match(toml, /codexbar-provider-kit = \{ path = "\.\.\/\.\.\/provider-kit", features = \["test-support"\] \}/);
  assert.match(toml, /ts = \["codexbar-provider-kit\/ts", "dep:ts-rs"\]/);
  // [package] fields other than name come from the claude template
  assert.match(toml, /description = "claude group crate"/);
  assert.match(toml, /workspace = true/);

  // generated lib.rs
  const lib = fs.readFileSync(
    path.join(root, "rust/provider-groups/g01/src/lib.rs"),
    "utf8",
  );
  assert.match(lib, /\/\/! Fake provider crate\./);
  assert.match(lib, /use codexbar_base::\*;/);
  assert.match(lib, /pub use codexbar_provider_kit::providers::\*;/);
  for (const m of ["linkeda", "linkedb", "sharedmod"]) {
    assert.match(lib, new RegExp(`pub mod ${m};`));
  }

  // facade mod.rs: pub mods removed, group re-export added, use lines kept
  const facade = fs.readFileSync(
    path.join(root, "rust/providers/src/providers/mod.rs"),
    "utf8",
  );
  assert.ok(!/^pub mod linkeda;/m.test(facade));
  assert.ok(/^pub mod mid;/m.test(facade));
  assert.match(
    facade,
    /pub use codexbar_providers_g01::providers::\{linkeda, linkedb, sharedmod\};/,
  );
  assert.match(facade, /pub use linkeda::LinkedaProvider;/);

  // root Cargo.toml members
  const rootToml = fs.readFileSync(path.join(root, "Cargo.toml"), "utf8");
  assert.match(rootToml, /"rust\/provider-groups\/g01",/);
  assert.match(rootToml, /"rust\/provider-groups\/g02",/);

  // local-check.ps1 ci-tests-a carries every group package
  const ps1 = fs.readFileSync(path.join(root, "scripts/local-check.ps1"), "utf8");
  assert.match(
    ps1,
    /'ci-tests-a' \{ @\("-p", "codexbar-providers", "-p", "codexbar-providers-g01", "-p", "codexbar-providers-g02"\) \}/,
  );
  assert.ok(!/'ci-tests-b' \{ @\([^)]*codexbar-providers-g01/.test(ps1));

  // precheck-win-clippy.sh carries group -p flags
  const sh = fs.readFileSync(path.join(root, "scripts/precheck-win-clippy.sh"), "utf8");
  assert.match(sh, /-p codexbar-providers -p codexbar-providers-g01 -p codexbar-providers-g02 -p codexbar/);

  // check still passes in the moved layout
  const c = run(root, "check");
  assert.equal(c.status, 0, c.stderr);

  // rerun: nothing changes
  const before = snapshot(root);
  const r2 = run(root, "apply");
  assert.equal(r2.status, 0, r2.stderr);
  assert.match(r2.stdout, /nothing to do/);
  const after = snapshot(root);
  assert.deepEqual([...after.keys()].sort(), [...before.keys()].sort());
  for (const [k, v] of before) assert.deepEqual(after.get(k), v, k);
});

// ------------------------------------------------------- review findings

test("links are recorded for path and nested braced imports", () => {
  const root = makeRepo();
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace("pub mod mid;", "pub mod mid;\npub mod pathlink;")
      .replace(
        "pub use mid::MidProvider;",
        "pub use mid::MidProvider;\npub use pathlink::PathlinkProvider;",
      ),
  );
  const dir = path.join(root, "rust/providers/src/providers/pathlink");
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(
    path.join(dir, "mod.rs"),
    `pub struct PathlinkProvider;\n` +
      `use crate::providers::{linkeda::Usage, sharedmod::{A, B}, solo};\n` +
      `use super::{linkedb::Thing, s1};\n` +
      PAD(100, "pathlink"),
  );
  const { links } = scanTree(root);
  const targets = new Set(
    links.filter((l) => l.from === "pathlink").map((l) => l.to),
  );
  for (const t of ["linkeda", "sharedmod", "solo", "linkedb", "s1"]) {
    assert.ok(targets.has(t), `pathlink should link ${t}`);
  }
});

test("propose keeps an over-cap linked unit in the facade and warns", () => {
  const root = makeRepo();
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace("pub mod mid;", "pub mod mid;\npub mod hugea;\npub mod hugeb;")
      .replace(
        "pub use mid::MidProvider;",
        "pub use mid::MidProvider;\npub use hugea::HugeaProvider;\npub use hugeb::HugebProvider;",
      ),
  );
  for (const [rel, content] of Object.entries({
    ...providerDir("hugea", 12000, "use crate::providers::hugeb::HugebProvider;\n"),
    ...providerDir("hugeb", 12000),
  })) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), content);
  }
  const r = run(root, "propose");
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stderr, /warning: linked unit \(hugea, hugeb\).*facade/);
  const { groups, facade } = readJson(root);
  assert.ok(facade.includes("hugea"), "hugea should stay in the facade");
  assert.ok(facade.includes("hugeb"), "hugeb should stay in the facade");
  assert.ok(!Object.values(groups).flat().includes("hugea"));
  assert.ok(!Object.values(groups).flat().includes("hugeb"));
  // propose never writes a config that check rejects
  assert.equal(run(root, "check").status, 0);
});

test("check rejects a grouped provider that references facade-only symbols", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const g = Object.keys(d.groups)[0];
  d.groups[g].push("mid");
  d.facade = d.facade.filter((x) => x !== "mid");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const r = run(root, "check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /'mid'/);
  assert.match(r.stderr, /build_fetch_context/);
});

test("apply re-exports moved providers' pub use lines inside the group crate", () => {
  const root = makeRepo();
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace(
        "pub use linkeda::LinkedaProvider;",
        "pub use linkeda::{LinkedaProvider, LinkedaRegion};",
      ),
  );
  commitAll(root);
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const lib = fs.readFileSync(
    path.join(root, "rust/provider-groups/g01/src/lib.rs"),
    "utf8",
  );
  assert.match(lib, /pub use linkeda::\{LinkedaProvider, LinkedaRegion\};/);
});

test("apply rewrites pub(crate) to pub in moved provider files", () => {
  const root = makeRepo();
  const modFile = path.join(
    root,
    "rust/providers/src/providers/linkeda/mod.rs",
  );
  fs.writeFileSync(
    modFile,
    fs
      .readFileSync(modFile, "utf8")
      .replace(
        "use crate::providers::linkedb::LinkedbProvider;",
        "use crate::providers::linkedb::LinkedbProvider;\npub(crate) fn hidden_helper() {}\npub(crate) mod cost_cli;",
      ),
  );
  fs.writeFileSync(
    path.join(root, "rust/providers/src/providers/linkeda/cost_cli.rs"),
    "pub(crate) static LINKEDA_COST: u32 = 1;\n",
  );
  commitAll(root);
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const moved = fs.readFileSync(
    path.join(root, "rust/provider-groups/g01/src/providers/linkeda/mod.rs"),
    "utf8",
  );
  assert.ok(!moved.includes("pub(crate)"), "mod.rs keeps pub(crate)");
  assert.match(moved, /pub fn hidden_helper\(\)/);
  assert.match(moved, /pub mod cost_cli;/);
  const sub = fs.readFileSync(
    path.join(root, "rust/provider-groups/g01/src/providers/linkeda/cost_cli.rs"),
    "utf8",
  );
  assert.ok(!sub.includes("pub(crate)"), "cost_cli.rs keeps pub(crate)");
  assert.match(sub, /pub static LINKEDA_COST/);
});

test("a single-file provider's companion directory moves and counts its lines", () => {
  const root = makeRepo();
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace("pub mod solo;", "pub mod psolo;\npub mod solo;")
      .replace(
        "pub use solo::SoloProvider;",
        "pub use psolo::PsoloProvider;\npub use solo::SoloProvider;",
      ),
  );
  fs.mkdirSync(path.join(root, "rust/providers/src/providers/psolo"), {
    recursive: true,
  });
  fs.writeFileSync(
    path.join(root, "rust/providers/src/providers/psolo.rs"),
    `pub struct PsoloProvider;\npub mod cost_cli;\n${PAD(120, "psolo")}`,
  );
  fs.writeFileSync(
    path.join(root, "rust/providers/src/providers/psolo/cost_cli.rs"),
    `pub(crate) static PSOLO_COST: u32 = 1;\n${PAD(60, "pcost")}`,
  );
  commitAll(root);
  const tree = scanTree(root);
  const psoloLines = tree.info.get("psolo").lines;
  assert.ok(
    psoloLines > 170,
    `psolo should count its companion files, got ${psoloLines}`,
  );
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const { groups } = readJson(root);
  const g = Object.keys(groups).find((k) => groups[k].includes("psolo"));
  assert.ok(g, "psolo must be grouped");
  const base = path.join(root, `rust/provider-groups/${g}/src/providers`);
  assert.ok(fs.existsSync(path.join(base, "psolo.rs")));
  assert.ok(fs.existsSync(path.join(base, "psolo/cost_cli.rs")));
  const moved = fs.readFileSync(path.join(base, "psolo/cost_cli.rs"), "utf8");
  assert.match(moved, /pub static PSOLO_COST/);
  assert.ok(!fs.existsSync(path.join(root, "rust/providers/src/providers/psolo.rs")));
  assert.ok(!fs.existsSync(path.join(root, "rust/providers/src/providers/psolo")));
});

test("apply validates every member before writing; a bad member changes nothing", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  d.groups[Object.keys(d.groups)[0]].push("ghost");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /ghost/);
  const after = snapshot(root);
  assert.deepEqual([...after.keys()].sort(), [...before.keys()].sort());
  for (const [k, v] of before) assert.deepEqual(after.get(k), v, k);
});

test("apply declares group crates in rust/providers/Cargo.toml and forwards features", () => {
  const root = makeRepo({ withClaudeTemplate: false });
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const toml = fs.readFileSync(
    path.join(root, "rust/providers/Cargo.toml"),
    "utf8",
  );
  assert.match(
    toml,
    /codexbar-providers-g01 = \{ path = "\.\.\/provider-groups\/g01" \}/,
  );
  assert.match(
    toml,
    /codexbar-providers-g02 = \{ path = "\.\.\/provider-groups\/g02" \}/,
  );
  assert.match(toml, /test-support = \[[^\]]*"codexbar-providers-g01\/test-support"/);
  assert.match(toml, /test-support = \[[^\]]*"codexbar-providers-g02\/test-support"/);
  assert.match(toml, /ts = \[[^\]]*"codexbar-providers-g01\/ts"/);
  const g01 = fs.readFileSync(
    path.join(root, "rust/provider-groups/g01/Cargo.toml"),
    "utf8",
  );
  assert.match(
    g01,
    /test-support = \[[^\]]*"codexbar-base\/test-support"[^\]]*"codexbar-provider-kit\/test-support"/,
  );
});

test("apply puts allow(dead_code) inside the generated providers module", () => {
  const root = makeRepo();
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const lib = fs.readFileSync(path.join(root, "rust/provider-groups/g01/src/lib.rs"), "utf8");
  assert.match(lib, /pub mod providers \{\n    #!\[allow\(\n        dead_code,/);
});

test("apply leaves an existing group crate that already declares its members", () => {
  const root = makeRepo();
  run(root, "propose");
  const groups = readJson(root).groups;
  const [g] = Object.keys(groups).filter((k) => k.startsWith("g")).sort();
  const crate = path.join(root, "rust/provider-groups", g);
  fs.mkdirSync(path.join(crate, "src"), { recursive: true });
  const kept =
    "//! hand-kept\npub mod providers {\n" +
    groups[g].map((m) => `    pub mod ${m};`).join("\n") +
    "\n}\n";
  fs.writeFileSync(path.join(crate, "src/lib.rs"), kept);
  fs.writeFileSync(path.join(crate, "Cargo.toml"), "# hand-kept\n");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  assert.equal(fs.readFileSync(path.join(crate, "src/lib.rs"), "utf8"), kept);
  assert.equal(fs.readFileSync(path.join(crate, "Cargo.toml"), "utf8"), "# hand-kept\n");
});

test("apply and check reject a group name that leaves rust/provider-groups", () => {
  const root = makeRepo();
  run(root, "propose");
  const file = path.join(root, "rust/provider-groups/groups.json");
  const data = JSON.parse(fs.readFileSync(file, "utf8"));
  const [g] = Object.keys(data.groups).filter((k) => k.startsWith("g")).sort();
  data.groups["../../escape"] = data.groups[g];
  delete data.groups[g];
  fs.writeFileSync(file, JSON.stringify(data, null, 2));
  commitAll(root);
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /group name '\.\.\/\.\.\/escape'/);
  assert.deepEqual(snapshot(root), before);
  assert.equal(fs.existsSync(path.join(root, "..", "escape")), false);
  assert.equal(run(root, "check").status, 1);
});

test("apply keeps non-group packages in the ci-tests-a arm", () => {
  const root = makeRepo();
  const ps1 = path.join(root, "scripts/local-check.ps1");
  fs.writeFileSync(ps1, fs.readFileSync(ps1, "utf8").replace(/('ci-tests-a'\s*\{\s*@\()/, '$1"-p", "codexbar-provider-kit", '));
  commitAll(root);
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const arm = fs.readFileSync(ps1, "utf8").match(/'ci-tests-a'[^\n]*/)[0];
  assert.match(arm, /"codexbar-provider-kit"/);
  assert.match(arm, /"codexbar-providers-g01"/);
});

test("links are recorded for braced imports with comments", () => {
  const root = makeRepo();
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace("pub mod mid;", "pub mod mid;\npub mod pathlink;")
      .replace(
        "pub use mid::MidProvider;",
        "pub use mid::MidProvider;\npub use pathlink::PathlinkProvider;",
      ),
  );
  const dir = path.join(root, "rust/providers/src/providers/pathlink");
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(
    path.join(dir, "mod.rs"),
    `pub struct PathlinkProvider;\n` +
      `use crate::providers::{\n    // leading } note\n    linkeda::Usage,\n    /* c { /* nested */ } */ solo,\n};\n` +
      `use super::{ linkedb::Thing /* { /* nested */ } */, s1 };\n` +
      PAD(100, "pathlink"),
  );
  const { links } = scanTree(root);
  const targets = new Set(
    links.filter((l) => l.from === "pathlink").map((l) => l.to),
  );
  for (const t of ["linkeda", "solo", "linkedb", "s1"]) {
    assert.ok(targets.has(t), `pathlink should link ${t}`);
  }
});

test("propose lists a linked singleton provider only once", () => {
  const root = makeRepo();
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace("pub mod big;", "pub mod antigravity;\npub mod big;\npub mod claude;")
      .replace(
        "pub use big::BigProvider;",
        "pub use antigravity::AntigravityProvider;\npub use big::BigProvider;\npub use claude::ClaudeProvider;",
      ),
  );
  for (const [rel, content] of Object.entries({
    ...providerDir("claude", 100, "use crate::providers::antigravity::AntigravityProvider;\n"),
    ...providerDir("antigravity", 100),
  })) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), content);
  }
  const r = run(root, "propose");
  assert.equal(r.status, 0, r.stderr);
  const { groups } = readJson(root);
  const all = Object.values(groups).flat();
  assert.equal(all.filter((m) => m === "claude").length, 1);
  assert.equal(all.filter((m) => m === "antigravity").length, 1);
  assert.equal(run(root, "check").status, 0);
});

test("check and apply reject a group named facade", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const first = Object.keys(d.groups)[0];
  d.groups.facade = d.groups[first];
  delete d.groups[first];
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const c = run(root, "check");
  assert.equal(c.status, 1);
  assert.match(c.stderr, /reserved/);
  const before = snapshot(root);
  const a = run(root, "apply");
  assert.equal(a.status, 1);
  assert.match(a.stderr, /reserved/);
  assert.deepEqual(snapshot(root), before);
});

test("apply handles a TOML feature array whose last item has an inline comment", () => {
  const root = makeRepo();
  const tomlPath = path.join(root, "rust/providers/Cargo.toml");
  fs.writeFileSync(
    tomlPath,
    fs.readFileSync(tomlPath, "utf8").replace(
      'test-support = ["codexbar-base/test-support"]',
      'test-support = [\n    "codexbar-base/test-support" # base seam\n]',
    ),
  );
  commitAll(root);
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const toml = fs.readFileSync(tomlPath, "utf8");
  assert.match(
    toml,
    /"codexbar-base\/test-support", # base seam\n    "codexbar-providers-g01\/test-support",/,
  );
});

test("apply refuses to split a linked pair before moving anything", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const keys = Object.keys(d.groups).sort();
  const home = keys.find((k) => d.groups[k].includes("linkedb"));
  const other = keys.find((k) => k !== home);
  d.groups[home].splice(d.groups[home].indexOf("linkedb"), 1);
  d.groups[other].push("linkedb");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /linked pair split/);
  assert.deepEqual(snapshot(root), before);
});

test("apply refuses a grouped provider that references facade-only symbols", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const g02 = Object.keys(d.groups).sort().find((k) => d.groups[k].includes("big"));
  d.groups[g02].push("mid");
  d.facade = d.facade.filter((x) => x !== "mid");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /facade-only symbol/);
  assert.deepEqual(snapshot(root), before);
});

test("apply refuses to move files into a group over the size cap", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const keys = Object.keys(d.groups).sort();
  const g01 = keys.find((k) => d.groups[k].includes("linkeda"));
  const bigHome = keys.find((k) => d.groups[k].includes("big"));
  d.groups[bigHome].splice(d.groups[bigHome].indexOf("big"), 1);
  d.groups[g01].push("big");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /> 20000/);
  assert.deepEqual(snapshot(root), before);
});

test("apply ignores an old over-cap group it does not touch", () => {
  const root = makeRepo();
  run(root, "propose");
  let r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  fs.appendFileSync(
    path.join(root, "rust/provider-groups/g01/src/providers/linkeda/mod.rs"),
    PAD(10000, "fat"),
  );
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace("pub mod mid;", "pub mod mid;\npub mod newp;")
      .replace(
        "pub use mid::MidProvider;",
        "pub use mid::MidProvider;\npub use newp::NewpProvider;",
      ),
  );
  for (const [rel, content] of Object.entries(providerDir("newp", 50))) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), content);
  }
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const g02 = Object.keys(d.groups).sort().find((k) => d.groups[k].includes("big"));
  d.groups[g02].push("newp");
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  commitAll(root);
  r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  assert.ok(
    fs.existsSync(
      path.join(root, `rust/provider-groups/${g02}/src/providers/newp/mod.rs`),
    ),
  );
});

test("apply refuses a member that git does not track", () => {
  const root = makeRepo();
  run(root, "propose");
  spawnSync(
    "git",
    ["-C", root, "rm", "-r", "-q", "--cached", "rust/providers/src/providers/s1"],
    { encoding: "utf8" },
  );
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /not tracked/);
  assert.deepEqual(snapshot(root), before);
});

test("apply refuses a member directory holding an untracked file", () => {
  const root = makeRepo();
  run(root, "propose");
  fs.writeFileSync(
    path.join(root, "rust/providers/src/providers/s1/extra.rs"),
    "pub fn extra() {}\n",
  );
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /s1\/extra\.rs' is not tracked/);
  assert.deepEqual(snapshot(root), before);
});

test("apply refuses a member directory holding an ignored .rs file", () => {
  const root = makeRepo();
  run(root, "propose");
  fs.writeFileSync(path.join(root, ".gitignore"), "extra.rs\nnotes.tmp\n");
  const dir = path.join(root, "rust/providers/src/providers/s1");
  fs.writeFileSync(path.join(dir, "notes.tmp"), "scratch\n");
  fs.writeFileSync(path.join(dir, "extra.rs"), "pub fn extra() {}\n");
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /s1\/extra\.rs' is not tracked/);
  assert.doesNotMatch(r.stderr, /notes\.tmp/);
  assert.deepEqual(snapshot(root), before);

  // Other ignored files do not block the move.
  fs.unlinkSync(path.join(dir, "extra.rs"));
  const ok = run(root, "apply");
  assert.equal(ok.status, 0, ok.stderr);
});

test("apply names non-ASCII untracked and ignored .rs files it refuses", () => {
  const root = makeRepo();
  run(root, "propose");
  fs.writeFileSync(path.join(root, ".gitignore"), "ignor\u00e9.*\n");
  const dir = path.join(root, "rust/providers/src/providers/s1");
  const ignored = path.join(dir, "ignor\u00e9.rs");
  const untracked = path.join(dir, "\u65b0.rs");
  fs.writeFileSync(path.join(dir, "ignor\u00e9.tmp"), "scratch\n");
  fs.writeFileSync(ignored, "pub fn extra() {}\n");
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /s1\/ignor\u00e9\.rs' is not tracked/);
  assert.doesNotMatch(r.stderr, /\.tmp/);
  assert.deepEqual(snapshot(root), before);

  fs.unlinkSync(ignored);
  fs.writeFileSync(untracked, "pub fn extra() {}\n");
  const r2 = run(root, "apply");
  assert.equal(r2.status, 1);
  assert.match(r2.stderr, /s1\/\u65b0\.rs' is not tracked/);

  // A non-ASCII ignored file that is not a source does not block the move.
  fs.unlinkSync(untracked);
  const ok = run(root, "apply");
  assert.equal(ok.status, 0, ok.stderr);
});

test("apply preflights the root Cargo.toml member anchor", () => {
  const root = makeRepo();
  const rootToml = path.join(root, "Cargo.toml");
  fs.writeFileSync(
    rootToml,
    fs.readFileSync(rootToml, "utf8").replace('"rust/providers",', '"rust/providers", # x'),
  );
  commitAll(root);
  run(root, "propose");
  const before = snapshot(root);
  const r = run(root, "apply");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /member anchor/);
  assert.deepEqual(snapshot(root), before);
});

test("apply regenerates a group crate whose members are not inside pub mod providers", () => {
  const root = makeRepo();
  run(root, "propose");
  const groups = readJson(root).groups;
  const [g] = Object.keys(groups).filter((k) => k.startsWith("g")).sort();
  const crate = path.join(root, "rust/provider-groups", g);
  fs.mkdirSync(path.join(crate, "src"), { recursive: true });
  const old =
    "//! hand-kept\n" + groups[g].map((m) => `pub mod ${m};`).join("\n") + "\n";
  fs.writeFileSync(path.join(crate, "src/lib.rs"), old);
  fs.writeFileSync(path.join(crate, "Cargo.toml"), "# hand-kept\n");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  assert.match(
    fs.readFileSync(path.join(crate, "src/lib.rs"), "utf8"),
    /pub mod providers \{/,
  );
  assert.match(
    fs.readFileSync(path.join(crate, "Cargo.toml"), "utf8"),
    /name = "codexbar-providers-/,
  );
});

test("apply rewrites pub(crate) in a member moved into its group folder without a lib.rs", () => {
  const root = makeRepo();
  const s1Mod = path.join(root, "rust/providers/src/providers/s1/mod.rs");
  const solo = path.join(root, "rust/providers/src/providers/solo.rs");
  fs.appendFileSync(s1Mod, "pub(crate) fn hidden() {}\n");
  fs.appendFileSync(solo, "pub(crate) fn hidden() {}\n");
  commitAll(root);
  run(root, "propose");
  const g02 = path.join(root, "rust/provider-groups/g02/src/providers");
  fs.mkdirSync(g02, { recursive: true });
  const git = (...args) =>
    spawnSync("git", ["-C", root, ...args], { encoding: "utf8" });
  assert.equal(
    git("mv", "rust/providers/src/providers/s1", "rust/provider-groups/g02/src/providers/s1").status,
    0,
  );
  assert.equal(
    git("mv", "rust/providers/src/providers/solo.rs", "rust/provider-groups/g02/src/providers/solo.rs").status,
    0,
  );
  assert.ok(scanTree(root).info.get("s1").lines > 2000);
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  for (const rel of [
    "rust/provider-groups/g02/src/providers/s1/mod.rs",
    "rust/provider-groups/g02/src/providers/solo.rs",
  ]) {
    const text = fs.readFileSync(path.join(root, rel), "utf8");
    assert.match(text, /pub fn hidden/);
    assert.ok(!text.includes("pub(crate)"), `${rel} keeps pub(crate)`);
  }
  fs.appendFileSync(
    path.join(root, "rust/provider-groups/g02/src/providers/s1/mod.rs"),
    "pub(crate) fn later() {}\n",
  );
  const r2 = run(root, "apply");
  assert.equal(r2.status, 0, r2.stderr);
  assert.match(r2.stdout, /nothing to do/);
  assert.match(
    fs.readFileSync(
      path.join(root, "rust/provider-groups/g02/src/providers/s1/mod.rs"),
      "utf8",
    ),
    /pub\(crate\) fn later\(\)/,
  );
});

test("apply is a no-op after cargo fmt formats the group re-exports", () => {
  const root = makeRepo();
  run(root, "propose");
  const f = path.join(root, "rust/provider-groups/groups.json");
  const d = readJson(root);
  const g02 = Object.keys(d.groups)
    .sort()
    .find((k) => d.groups[k].includes("solo"));
  d.groups[g02] = d.groups[g02].filter((m) => m !== "solo");
  d.groups.solo = ["solo"];
  fs.writeFileSync(f, JSON.stringify(d, null, 2));
  let r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const ps1 = path.join(root, "scripts/local-check.ps1");
  fs.writeFileSync(
    ps1,
    fs.readFileSync(ps1, "utf8").replace(
      /('ci-tests-a' \{ @\([^)]*)\) \}/,
      '$1, "-p", "codexbar-desktop-gpui") }',
    ),
  );
  const modRs = path.join(root, "rust/providers/src/providers/mod.rs");
  fs.writeFileSync(
    modRs,
    fs.readFileSync(modRs, "utf8").replace(
      /(pub use codexbar_providers_\w+::providers::)\{([^}]*)\};/g,
      (_, head, body) => {
        const ms = body.split(", ").reverse();
        return ms.length === 1
          ? `${head}${ms[0]}; // note; kept`
          : `${head}{\n    // why; {these}\n    ${ms.join(", ")},\n}; /* a /* b */ c */`;
      },
    ),
  );
  // Comment openers and quotes inside literals do not start a comment.
  const literals = [
    '#![doc = "/*"]',
    '#![doc = r#"" /*"#]',
    `const Q: (char, char, &str) = ('"', '\\'', "\\" /*");`,
    "fn id<'a>(s: &'a str) -> &'a str { s }",
    "",
  ].join("\n");
  fs.writeFileSync(modRs, literals + fs.readFileSync(modRs, "utf8"));
  const before = snapshot(root);
  r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /nothing to do/);
  assert.deepEqual(snapshot(root), before);

  // A new member replaces the formatted lines with fresh single-line imports.
  fs.writeFileSync(
    modRs,
    fs
      .readFileSync(modRs, "utf8")
      .replace("pub mod mid;", "pub mod mid;\npub mod newp;")
      .replace(
        "pub use mid::MidProvider;",
        "pub use mid::MidProvider;\npub use newp::NewpProvider;",
      ),
  );
  for (const [rel, content] of Object.entries(providerDir("newp", 50))) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), content);
  }
  const d2 = readJson(root);
  const g02b = Object.keys(d2.groups)
    .sort()
    .find((k) => d2.groups[k].includes("big"));
  d2.groups[g02b].push("newp");
  fs.writeFileSync(f, JSON.stringify(d2, null, 2));
  commitAll(root);
  r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const facade = fs.readFileSync(modRs, "utf8");
  assert.equal(
    (facade.match(/codexbar_providers_g02::providers::/g) || []).length,
    1,
  );
  assert.match(facade, /codexbar_providers_g02::providers::\{big, newp, s1\};/);
  assert.ok(!/^ /m.test(facade), "no formatted indentation lines remain");
  assert.ok(facade.startsWith(literals), "literals stay unchanged");
});

test("apply adds new groups to every CircleCI cache-key group list", () => {
  const root = makeRepo();
  const cfg = path.join(root, ".circleci/config.yml");
  fs.mkdirSync(path.dirname(cfg), { recursive: true });
  const keyLine =
    '            - k-v6-{{ checksum "rust/provider-groups/claude/Cargo.toml" }}-{{ checksum "rust/providers/Cargo.toml" }}';
  const saveLine =
    '          key: k-v6-{{ checksum "rust/provider-groups/claude/Cargo.toml" }}-{{ checksum "rust/providers/Cargo.toml" }}';
  const lockLine = '            - k-{{ checksum "Cargo.lock" }}-';
  fs.writeFileSync(cfg, `${keyLine}\n${saveLine}\n${lockLine}\n`);
  commitAll(root);
  run(root, "propose");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const lines = fs.readFileSync(cfg, "utf8").split("\n");
  const wantGroups =
    /"rust\/provider-groups\/claude\/Cargo\.toml" \}\}-\{\{ checksum "rust\/provider-groups\/g01\/Cargo\.toml" \}\}-\{\{ checksum "rust\/provider-groups\/g02\/Cargo\.toml" \}\}-\{\{ checksum "rust\/providers\/Cargo\.toml" \}\}/;
  assert.match(lines[0], wantGroups);
  assert.match(lines[1], wantGroups);
  assert.equal(lines[2], lockLine);
  const before = fs.readFileSync(cfg, "utf8");
  const r2 = run(root, "apply");
  assert.equal(r2.status, 0, r2.stderr);
  assert.match(r2.stdout, /nothing to do/);
  assert.equal(fs.readFileSync(cfg, "utf8"), before);
});

test("group members are only the direct modules of the providers block", () => {
  const lib = `//! pub mod providers { pub mod doc; }
/* pub mod providers {
    pub mod commented_block;
} */
mod other {
    pub mod providers {
        pub mod elsewhere;
    }
}
pub mod outside;
declare!(pub mod providers { pub mod macro_block_ghost; });
pub mod providers {
    #![doc = "} pub mod literal;"]
    pub mod first;
    // pub mod line_comment;
    /*
    pub mod block_comment;
    /* } */
    pub mod nested_comment;
    */
    pub mod inline {
        pub mod nested;
        pub mod deeper {
            pub mod deepest;
}
    }
    declare!(pub mod paren_ghost;);
    declare![pub mod bracket_ghost;];
    declare!(wrap![pub mod nested_ghost;]);
    pub use codexbar_provider_kit::providers::*;
    pub mod second; pub mod third;
    #[cfg(windows)]
    pub mod last;
}
pub mod after;
`;
  const want = ["first", "second", "third", "last"];
  assert.deepEqual(groupCrateMembers(lib), want);
  assert.deepEqual(groupCrateMembers(lib.replaceAll("\n", "\r\n")), want);
  assert.deepEqual(groupCrateMembers("pub mod providers;\npub mod a;\n"), []);
  assert.deepEqual(groupCrateMembers("pub mod providers {}\npub mod a;\n"), []);
});

test("apply regenerates a group crate that only nests or comments out a member", () => {
  const root = makeRepo();
  run(root, "propose");
  const groups = readJson(root).groups;
  const [g] = Object.keys(groups).filter((k) => k.startsWith("g")).sort();
  const [hidden, ...rest] = groups[g];
  const crate = path.join(root, "rust/provider-groups", g);
  fs.mkdirSync(path.join(crate, "src"), { recursive: true });
  fs.writeFileSync(
    path.join(crate, "src/lib.rs"),
    "pub mod providers {\n" +
      rest.map((m) => `    pub mod ${m};\n`).join("") +
      `    /*\n    pub mod ${hidden};\n    */\n` +
      `    pub mod inline {\n        pub mod ${hidden};\n    }\n}\n`,
  );
  fs.writeFileSync(path.join(crate, "Cargo.toml"), "# hand-kept\n");
  const r = run(root, "apply");
  assert.equal(r.status, 0, r.stderr);
  const lib = fs.readFileSync(path.join(crate, "src/lib.rs"), "utf8");
  assert.deepEqual(groupCrateMembers(lib), [...groups[g]].sort());
  assert.doesNotMatch(lib, /inline/);
});
