import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const scopeScript = join(here, "frontend-check-scope.mjs");
const workflow = readFileSync(join(here, "..", "workflows", "frontend-check.yml"), "utf8");
const GIT = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
const SHA_KEY = /^[0-9a-f]{64}$/;
const SAME_REPO = /head\.repo\.full_name==github\.repository|github\.repository==[^&|]*head\.repo\.full_name/;
const SHARD_ONE = /matrix\.shard==1|1==matrix\.shard/;

// Small stand-ins for every file the scope step and the key read.
const STAND_INS = {
  "apps/desktop-tauri/src/App.tsx": "export const App = 1;\n",
  "Cargo.lock": "# lock\n",
  "rust/src/lib.rs": "pub fn lib() {}\n",
  "rust/src/locale.rs": "pub const LOCALE: u8 = 1;\n",
  "rust/src/core/provider/spec.rs": "pub struct Spec;\n",
  "apps/desktop-gpui/Cargo.toml": "[package]\nname = \"desktop-gpui\"\n",
  "vendor/tray-icon/LICENSE-MIT": "MIT\n",
  "apps/desktop-gpui/vendor/x/LICENSE": "license\n",
  "scripts/local-check.ps1": "# local check\n",
  ".github/workflows/frontend-check.yml": "name: stub\n",
  "docs/a.md": "# doc\n",
};

function git(cwd, args) {
  return execFileSync("git", GIT.concat(args), { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
}

function tempDir(t) {
  const dir = mkdtempSync(join(tmpdir(), "frontend-check-inputs-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function writeRepoFile(repo, path, content) {
  const full = join(repo, path);
  mkdirSync(dirname(full), { recursive: true });
  writeFileSync(full, content);
}

function newRepo(t) {
  const repo = join(tempDir(t), "repo");
  mkdirSync(repo);
  git(repo, ["init", "-q"]);
  for (const [path, content] of Object.entries(STAND_INS)) writeRepoFile(repo, path, content);
  writeRepoFile(repo, ".github/scripts/frontend-check-scope.mjs", readFileSync(scopeScript, "utf8"));
  return repo;
}

function commitAll(repo, message) {
  git(repo, ["add", "-A"]);
  git(repo, ["commit", "-q", "--allow-empty", "-m", message]);
  return git(repo, ["rev-parse", "HEAD"]);
}

function cloneOf(repo, name) {
  const target = join(dirname(repo), name);
  git(dirname(repo), ["clone", "-q", "--depth", "2", "file://" + repo, target]);
  return target;
}

// Main is the first parent and the PR head the second, as on a hosted pull_request checkout.
function mergeCheckout(t, prEdit, mainEdit) {
  const repo = newRepo(t);
  const base = commitAll(repo, "base");
  git(repo, ["checkout", "-q", "-B", "pr-branch", base]);
  prEdit(repo);
  const pr = commitAll(repo, "pr");
  git(repo, ["checkout", "-q", "-B", "main-branch", base]);
  mainEdit(repo);
  const main = commitAll(repo, "main");
  git(repo, ["checkout", "-q", "--detach", main]);
  git(repo, ["merge", "-q", "--no-ff", "--no-edit", pr]);
  const merge = git(repo, ["rev-parse", "HEAD"]);
  return { base, pr, main, merge, clone: cloneOf(repo, "clone") };
}

function indentOf(line) {
  return line.match(/^ */)[0].length;
}

// Value of a YAML key in a step: the rest of the line, or the indented block under it.
function blockOf(step, key) {
  const lines = step.split("\n");
  const start = lines.findIndex((line) => new RegExp("^\\s*(?:-\\s+)?" + key + ":").test(line));
  if (start === -1) return null;
  const at = lines[start].indexOf(key + ":");
  const rest = lines[start].slice(at + key.length + 1).trim();
  if (rest !== "" && !/^[|>][-+]?$/.test(rest)) return rest;
  const body = [];
  for (const line of lines.slice(start + 1)) {
    if (line.trim() === "") {
      body.push("");
      continue;
    }
    if (indentOf(line) <= at) break;
    body.push(line);
  }
  const nonBlank = body.filter((line) => line.trim() !== "");
  const min = nonBlank.length ? Math.min(...nonBlank.map(indentOf)) : 0;
  return body.map((line) => (line.trim() === "" ? "" : line.slice(min))).join("\n").trim();
}

function norm(text) {
  return String(text || "").replace(/\u0024\{\{|\}\}/g, "").replace(/['"\s]/g, "");
}

function collapse(text) {
  return String(text || "").replace(/\s+/g, " ").trim();
}

function jobLines(name) {
  const lines = workflow.split("\n");
  const start = lines.indexOf("  " + name + ":");
  assert.notEqual(start, -1, "frontend-check.yml has no job named " + name);
  let end = start + 1;
  while (end < lines.length && !/^(?: {2}[A-Za-z0-9_-]+:\s*$|\S)/.test(lines[end])) end += 1;
  return lines.slice(start + 1, end).filter((line) => !/^\s*#/.test(line));
}

function stepsOf(name) {
  const lines = jobLines(name);
  const at = lines.findIndex((line) => /^ {4}steps:\s*$/.test(line));
  assert.notEqual(at, -1, "job " + name + " has no steps:");
  const steps = [];
  for (const line of lines.slice(at + 1)) {
    if (/^ {6}-(\s|$)/.test(line)) steps.push([line]);
    else if (steps.length > 0) steps[steps.length - 1].push(line);
  }
  return steps.map((step) => step.join("\n"));
}

function outputsText(job) {
  const lines = jobLines(job);
  const start = lines.findIndex((line) => /^ {4}outputs:\s*$/.test(line));
  const end = lines.findIndex((line) => /^ {4}steps:\s*$/.test(line));
  if (start === -1 || end === -1 || end < start) return "";
  return lines.slice(start + 1, end).join("\n");
}

function findStep(steps, pattern, what) {
  const step = steps.find((s) => pattern.test(s));
  assert.ok(step, "frontend-check.yml: no step with " + what);
  return step;
}

function scopeStepRun() {
  const step = stepsOf("scope").find((s) => /^\s*(?:-\s+)?id:\s*["']?scope["']?\s*$/m.test(s));
  assert.ok(step, "frontend-check.yml: the scope job has no step with id: scope");
  const run = blockOf(step, "run");
  assert.ok(run, "frontend-check.yml: the scope step has no run: block");
  return run + "\n";
}

// Runs the scope step's run block in a checkout, the way the hosted job does.
function runScope(t, checkout, event, head, base) {
  const dir = tempDir(t);
  const script = join(dir, "scope-step.sh");
  const output = join(dir, "github-output");
  writeFileSync(script, scopeStepRun());
  writeFileSync(output, "");
  const result = spawnSync("bash", ["-e", script], {
    cwd: checkout,
    encoding: "utf8",
    env: Object.assign({}, process.env, { EVENT: event, HEAD: head, BASE: base, GITHUB_OUTPUT: output }),
  });
  assert.equal(result.status, 0, "scope step exited " + result.status + ": " + result.stderr);
  const values = {};
  for (const line of readFileSync(output, "utf8").split("\n")) {
    const eq = line.indexOf("=");
    if (eq > 0) values[line.slice(0, eq)] = line.slice(eq + 1);
  }
  return values;
}

// The key the scope script prints for a base and head, run from the checkout.
function keyFor(repo, base, head) {
  const result = spawnSync(process.execPath, [".github/scripts/frontend-check-scope.mjs", base, head], {
    cwd: repo,
    encoding: "utf8",
  });
  assert.equal(result.status, 0, "scope script exited " + result.status + ": " + result.stderr);
  const match = result.stdout.match(/^key=([0-9a-f]{64})$/m);
  assert.ok(match, "frontend-check-scope.mjs printed no key=<64 hex> line on stdout:\n" + result.stdout);
  return match[1];
}

const noEdit = () => {};
const editLib = (repo) => writeRepoFile(repo, "rust/src/lib.rs", "pub fn lib() { 2 }\n");
const editApp = (repo) => writeRepoFile(repo, "apps/desktop-tauri/src/App.tsx", "export const App = 2;\n");

test("a PR behind a main that changed App.tsx does not run when the PR changes no frontend input", (t) => {
  const m = mergeCheckout(t, editLib, editApp);
  const out = runScope(t, m.clone, "pull_request", m.pr, m.main);
  assert.equal(out.run, "false", "the PR changes only rust/src/lib.rs, so the shards must not start");
});

test("a PR that changes a frontend input runs with a 64-hex key", (t) => {
  // Main must not touch App.tsx here, or the merge of the two App.tsx edits would conflict.
  const m = mergeCheckout(t, (repo) => {
    editLib(repo);
    editApp(repo);
  }, (repo) => writeRepoFile(repo, "docs/a.md", "# doc on main\n"));
  const out = runScope(t, m.clone, "pull_request", m.pr, m.main);
  assert.equal(out.run, "true", "the PR changes apps/desktop-tauri/src/App.tsx, so the shards must start");
  assert.match(out.key || "", SHA_KEY, "the scope step must write a 64-hex key= output");
});

test("the scope step fails open when HEAD is not the merge's second parent or the checkout is not a merge", (t) => {
  const m = mergeCheckout(t, editLib, noEdit);
  for (const [label, head] of [
    ["HEAD is the first parent", m.main],
    ["HEAD is an unknown commit", "1".repeat(40)],
  ]) {
    const out = runScope(t, m.clone, "pull_request", head, m.main);
    assert.equal(out.run, "true", label + ": the check must run");
  }
  const repo = newRepo(t);
  const base = commitAll(repo, "base");
  editLib(repo);
  const pr = commitAll(repo, "pr");
  const linear = cloneOf(repo, "linear");
  const out = runScope(t, linear, "pull_request", pr, base);
  assert.equal(out.run, "true", "a checkout that is not a merge commit must run the check");
});

test("merge_group skips the shards and workflow_dispatch runs them", (t) => {
  const m = mergeCheckout(t, noEdit, noEdit);
  assert.equal(runScope(t, m.clone, "merge_group", m.pr, m.main).run, "false", "merge_group must skip");
  assert.equal(runScope(t, m.clone, "workflow_dispatch", m.pr, m.main).run, "true", "workflow_dispatch must run");
});

test("the key ignores files the slice does not read and changes for each file it reads", (t) => {
  const repo = newRepo(t);
  const base = commitAll(repo, "base");
  editLib(repo);
  // The script prints a key only with run=true, so every head must differ from base in a frontend input.
  editApp(repo);
  writeRepoFile(repo, ".circleci/config.yml", "version: 2.1\n");
  const s0 = commitAll(repo, "s0");
  const key0 = keyFor(repo, base, s0);

  const unread = [
    ["rust/src/lib.rs", "pub fn lib() { 3 }\n"],
    ["docs/a.md", "# doc 2\n"],
    [".circleci/config.yml", "version: 2.1\n# more\n"],
  ];
  for (const [path, content] of unread) {
    writeRepoFile(repo, path, content);
    const head = commitAll(repo, "unread " + path);
    assert.equal(keyFor(repo, base, head), key0, path + " is not read by the slice, so the key must not change");
  }

  const reads = [
    ["apps/desktop-tauri/src/App.tsx", "export const App = 9;\n"],
    ["Cargo.lock", "# lock 2\n"],
    ["rust/src/core/provider/spec.rs", "pub struct Spec2;\n"],
    ["rust/src/locale.rs", "pub const LOCALE: u8 = 2;\n"],
    ["apps/desktop-gpui/Cargo.toml", "[package]\nname = \"desktop-gpui-2\"\n"],
    ["vendor/tray-icon/LICENSE-MIT", "MIT 2\n"],
    ["apps/desktop-gpui/vendor/x/LICENSE", "license 2\n"],
    ["scripts/local-check.ps1", "# local check 2\n"],
    [".gitattributes", "*.tsx text eol=crlf\n"],
    ["apps/.gitattributes", "*.tsx text eol=crlf\n"],
    [".github/workflows/frontend-check.yml", "name: stub 2\n"],
  ];
  let n = 0;
  for (const [path, content] of reads) {
    n += 1;
    git(repo, ["checkout", "-q", "-B", "edit-" + n, s0]);
    writeRepoFile(repo, path, content);
    const head = commitAll(repo, "edit " + path);
    assert.notEqual(keyFor(repo, base, head), key0, path + " is read by the slice, so the key must change");
  }

  git(repo, ["checkout", "-q", "-B", "rename", s0]);
  git(repo, ["mv", "apps/desktop-tauri/src/App.tsx", "apps/desktop-tauri/src/Moved.tsx"]);
  const renamed = commitAll(repo, "rename");
  assert.notEqual(keyFor(repo, base, renamed), key0, "renaming a file under apps/desktop-tauri/src must change the key");

  git(repo, ["checkout", "-q", "-B", "delete", s0]);
  git(repo, ["rm", "-q", "apps/desktop-tauri/src/App.tsx"]);
  const deleted = commitAll(repo, "delete");
  assert.notEqual(keyFor(repo, base, deleted), key0, "deleting a file under apps/desktop-tauri/src must change the key");
});

test("needsFrontendCheck keeps its answers for the locale, vendor, Cargo.toml and frontend paths", async () => {
  const scope = await import(pathToFileURL(scopeScript).href);
  assert.equal(typeof scope.needsFrontendCheck, "function", "frontend-check-scope.mjs does not export needsFrontendCheck");
  for (const file of ["rust/src/locale.rs", "vendor/tray-icon/LICENSE-MIT", "apps/desktop-gpui/Cargo.toml"]) {
    assert.equal(scope.needsFrontendCheck([file]), false, file + " must not start the check");
  }
  for (const file of ["apps/desktop-tauri/src/App.tsx", "Cargo.lock", "rust/src/core/provider/spec.rs"]) {
    assert.equal(scope.needsFrontendCheck([file]), true, file + " must start the check");
  }
});

test("the marker is restored in the scope job and saved in the gate job after the verdict", () => {
  const restore = findStep(stepsOf("scope"), /uses:\s*["']?actions\/cache\/restore/, "actions/cache/restore in the scope job");
  const gate = stepsOf("gate");
  const check = gate.findIndex((s) => /SCOPE/.test(s) && /SHARDS/.test(s) && /^\s*(?:-\s+)?run:/m.test(s));
  assert.notEqual(check, -1, "the gate job has no run step that checks SCOPE and SHARDS");
  const save = gate.findIndex((s) => /uses:\s*["']?actions\/cache\/save/.test(s));
  assert.ok(save > check, "the gate job needs an actions/cache/save step after the SCOPE and SHARDS check");
  const saveStep = gate[save];

  const restoreIf = norm(blockOf(restore, "if"));
  assert.match(restoreIf, /pull_request/, "marker restore if: must name pull_request");
  assert.match(restoreIf, SAME_REPO, "marker restore if: must require the head repo to equal github.repository");
  assert.match(restoreIf, /run_attempt/, "marker restore if: must name run_attempt");
  assert.match(restore, /lookup-only:\s*["']?true/, "marker restore must set lookup-only: true");
  assert.doesNotMatch(restore, /^\s*restore-keys:/m, "marker restore must have no restore-keys");
  assert.match(restore, /continue-on-error:\s*["']?true/, "marker restore must set continue-on-error: true");
  const restoreId = restore.match(/^\s*(?:-\s+)?id:\s*(\S+)/m);
  assert.ok(restoreId, "the marker restore step needs an id");
  const id = restoreId[1].replace(/["']/g, "");

  const outs = norm(outputsText("scope"));
  assert.ok(outs.includes("steps.scope.outputs.run"), "the scope job run output must read the scope step");
  assert.ok(outs.includes("steps." + id + ".outputs.cache-hit"), "the scope job run output must also read the marker cache-hit");

  // The save step may carry the conditions itself or require an earlier gate step that carries them.
  let saveIf = norm(blockOf(saveStep, "if"));
  const via = saveIf.match(/^steps\.([\w-]+)\.(?:outcome|conclusion)==success$/);
  if (via) {
    const idLine = new RegExp("^\\s*(?:-\\s+)?id:\\s*[\"']?" + via[1] + "[\"']?\\s*$", "m");
    const marker = gate.findIndex((s) => idLine.test(s));
    assert.ok(marker > check && marker < save, "the step that the marker save requires must sit between the verdict and the save");
    saveIf = norm(blockOf(gate[marker], "if"));
  }
  assert.match(saveIf, /needs\.frontend\.result==success/, "marker save if: must require needs.frontend.result == 'success'");
  assert.match(saveIf, /pull_request/, "marker save if: must name pull_request");
  assert.match(saveIf, SAME_REPO, "marker save if: must require a same-repository pull request");
  assert.match(saveStep, /continue-on-error:\s*["']?true/, "marker save must set continue-on-error: true");
  assert.match(saveStep, /timeout-minutes:/, "marker save must set a timeout");

  const restoreKey = (blockOf(restore, "key") || "");
  const saveKey = (blockOf(saveStep, "key") || "");
  assert.ok(restoreKey.includes("steps.scope.outputs.key"), "marker restore key must include the scope key output");
  assert.ok(outs.includes("key:steps.scope.outputs.key"), "the scope job must expose the scope step's key as its key output");
  assert.ok(saveKey.includes("needs.scope.outputs.key"), "marker save key must include needs.scope.outputs.key");
  const prefix = restoreKey.replace(/["']/g, "").split("\u0024{{")[0];
  assert.ok(prefix.length > 0, "marker restore key needs a literal prefix");
  assert.equal(saveKey.replace(/["']/g, "").split("\u0024{{")[0], prefix, "marker save and restore must use the same key prefix");

  const restorePath = collapse(blockOf(restore, "path"));
  assert.ok(restorePath.length > 0, "marker restore needs a path");
  assert.equal(collapse(blockOf(saveStep, "path")), restorePath, "marker save and restore must use the same path");
});

test("the verdict passes only when scope and shards are success or skipped", (t) => {
  const step = stepsOf("gate").find((s) => /^\s*(?:-\s+)?run:/m.test(s));
  assert.ok(step, "frontend-check.yml: the gate job has no run step");
  const run = blockOf(step, "run");
  assert.ok(run, "frontend-check.yml: the gate run step has no run: block");
  const file = join(tempDir(t), "verdict.sh");
  writeFileSync(file, run + "\n");
  const exitFor = (scope, shards) =>
    spawnSync("bash", ["-e", file], {
      encoding: "utf8",
      env: Object.assign({}, process.env, { SCOPE: scope, SHARDS: shards }),
    }).status;
  for (const [scope, shards] of [["success", "success"], ["success", "skipped"], ["skipped", "skipped"]]) {
    assert.equal(exitFor(scope, shards), 0, "scope=" + scope + " shards=" + shards + " must pass");
  }
  for (const [scope, shards] of [
    ["failure", "success"],
    ["cancelled", "success"],
    ["", "success"],
    ["success", "failure"],
    ["success", "cancelled"],
    ["success", ""],
  ]) {
    assert.notEqual(exitFor(scope, shards), 0, "scope=" + scope + " shards=" + shards + " must fail");
  }
});

test("the Rust toolchain, Cargo cache and Bun install only on shard 1", () => {
  const steps = stepsOf("frontend");
  for (const [pattern, what] of [
    [/uses:\s*["']?dtolnay\/rust-toolchain/, "Rust toolchain"],
    [/uses:\s*["']?actions\/cache@v4/, "Cargo cache"],
    [/uses:\s*["']?oven-sh\/setup-bun/, "Bun"],
  ]) {
    const matches = steps.filter((s) => pattern.test(s));
    assert.ok(matches.length > 0, "the frontend job has no " + what + " step");
    for (const s of matches) {
      const cond = blockOf(s, "if");
      assert.ok(cond !== null && SHARD_ONE.test(norm(cond)), what + " step must have if: matrix.shard == 1");
    }
  }
  for (const [pattern, what] of [
    [/uses:\s*["']?pnpm\/action-setup/, "pnpm"],
    [/uses:\s*["']?actions\/setup-node/, "Node"],
    [/local-check\.ps1/, "local-check"],
  ]) {
    const matches = steps.filter((s) => pattern.test(s));
    assert.ok(matches.length > 0, "the frontend job has no " + what + " step");
    for (const s of matches) {
      assert.doesNotMatch(s, /^\s*(?:-\s+)?if:/m, what + " step must run on both shards, so it has no if:");
    }
  }
});
