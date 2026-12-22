import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { needsFrontendCheck } from "./frontend-check-scope.mjs";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

test("runs for frontend sources and lockfiles", () => {
  assert.equal(needsFrontendCheck(["apps/desktop-tauri/src/App.tsx"]), true);
  assert.equal(needsFrontendCheck([".bun-version"]), true);
  assert.equal(needsFrontendCheck(["apps/desktop-tauri/pnpm-lock.yaml"]), true);
  assert.equal(needsFrontendCheck(["Cargo.lock"]), true);
  assert.equal(needsFrontendCheck(["rust/src/locale/en-US.ftl"]), true);
  assert.equal(needsFrontendCheck(["rust/provider-groups/g01/Cargo.toml"]), true);
  assert.equal(needsFrontendCheck(["scripts/local-check.ps1"]), true);
  assert.equal(needsFrontendCheck([".github/workflows/frontend-check.yml"]), true);
});

test("skips Rust-only, docs-only and CircleCI-only changes", () => {
  assert.equal(needsFrontendCheck(["rust/providers/src/providers/grok/mod.rs"]), false);
  assert.equal(needsFrontendCheck(["rust/provider-groups/claude/src/providers/claude/mod.rs"]), false);
  assert.equal(needsFrontendCheck(["rust/provider-groups/g01/src/providers/codex/mod.rs"]), false);
  assert.equal(needsFrontendCheck(["rust/provider-kit/src/providers/mod.rs"]), false);
  assert.equal(needsFrontendCheck(["apps/desktop-tauri/src-tauri/src/main.rs"]), false);
  assert.equal(needsFrontendCheck(["docs/CLI.md", "AGENTS.md"]), false);
  assert.equal(needsFrontendCheck([".circleci/config.yml", "scripts/circleci-pr-common.ps1"]), false);
});

test("a mixed change runs", () => {
  assert.equal(needsFrontendCheck(["rust/src/lib.rs", "apps/desktop-tauri/src/lib/tauri.ts"]), true);
});

test("an empty or missing list fails open", () => {
  assert.equal(needsFrontendCheck([]), true);
  assert.equal(needsFrontendCheck(undefined), true);
});

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    if (name === "node_modules" || name === "dist" || name === "generated") continue;
    const path = join(dir, name);
    if (statSync(path).isDirectory()) walk(path, out);
    else if (/\.(ts|tsx|mjs|js)$/.test(name)) out.push(path);
  }
  return out;
}

// Guards the skip: a frontend file that starts reading a new Rust-side path must
// add it to FRONTEND_READS, or Rust-only changes to it would skip the check.
test("every rust/ or src-tauri/ path the frontend reads triggers the check", () => {
  const app = join(repoRoot, "apps", "desktop-tauri");
  const sources = [
    ...walk(join(app, "src")),
    ...walk(join(app, "scripts")),
    ...walk(join(app, "tools")),
    join(app, "vite.config.ts"),
  ];
  const reads = /(?:import|readFile|new URL|REPO_ROOT|resolve\(|join\()/;
  const pathRef = /(?:^|[^\w-])((?:rust|src-tauri)\/[\w./-]*)/g;
  const missing = [];
  for (const file of sources) {
    for (const line of readFileSync(file, "utf8").split("\n")) {
      if (!reads.test(line)) continue;
      for (const match of line.matchAll(pathRef)) {
        const ref = match[1].startsWith("src-tauri/") ? `apps/desktop-tauri/${match[1]}` : match[1];
        // A folder reference without a trailing slash covers the files under it.
        const probe = /\.[\w]+$/.test(ref) ? ref : `${ref.replace(/\/$/, "")}/x`;
        if (!needsFrontendCheck([probe])) missing.push(`${file.slice(repoRoot.length + 1)}: ${match[1]}`);
      }
    }
  }
  assert.deepEqual(missing, [], "add these paths to FRONTEND_READS in frontend-check-scope.mjs");
});
