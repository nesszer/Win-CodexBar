// Tests for split.mjs: builds a tiny fake repo per case and drives the CLI.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { scanTree } from "./split.mjs";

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

const readJson = (root) =>
  JSON.parse(
    fs.readFileSync(path.join(root, "rust/provider-groups/groups.json"), "utf8"),
  );

function snapshot(root) {
  const out = new Map();
  (function walk(d) {
    for (const ent of fs.readdirSync(d, { withFileTypes: true })) {
      if (ent.name === ".git") continue;
      const f = path.join(d, ent.name);
      if (ent.isDirectory()) walk(f);
      else out.set(path.relative(root, f), fs.readFileSync(f));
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
