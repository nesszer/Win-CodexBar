// Decides whether a change needs the frontend check (.github/workflows/frontend-check.yml).
// The check runs on a paid Blacksmith Linux runner with a limited allowance, so it
// skips changes that cannot affect the frontend slice. Anything not clearly
// unrelated runs the check, and every error fails open.
//
//   node .github/scripts/frontend-check-scope.mjs <base-sha> <head-sha>
//     prints "run=true" or "run=false" (GitHub step output format) and why.

import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

// Files outside apps/desktop-tauri that the frontend slice reads: Cargo manifests and
// NOTICE (notices:check runs cargo metadata), locale files (vite and tests), the
// provider spec and bridge fixtures (tests), the Bun pin (.bun-version, installed
// before the lint step), and the check's own scripts.
// frontend-check-scope.test.mjs fails when a frontend source reads a rust/ or
// src-tauri/ path that this list doesn't cover.
export const FRONTEND_READS = [
  ".bun-version",
  "Cargo.lock",
  "Cargo.toml",
  "NOTICE",
  "rust/Cargo.toml",
  "rust/app/Cargo.toml",
  "rust/provider-kit/Cargo.toml",
  "rust/provider-groups/*/Cargo.toml",
  "rust/providers/Cargo.toml",
  "rust/src/locale/",
  "rust/src/core/provider/spec.rs",
  "apps/desktop-tauri/src-tauri/Cargo.toml",
  "apps/desktop-tauri/src-tauri/tauri.conf.json",
  "apps/desktop-tauri/src-tauri/src/commands/bridge/fixtures/",
  ".github/scripts/",
  ".github/workflows/frontend-check.yml",
  "scripts/local-check.ps1",
];

function matchesRead(file) {
  return FRONTEND_READS.some((entry) => {
    if (entry.endsWith("/")) return file.startsWith(entry);
    if (entry.includes("*")) {
      // One '*' matches a single path segment, e.g. a provider group name.
      const pattern = entry
        .split("*")
        .map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
        .join("[^/]*");
      return new RegExp(`^${pattern}$`).test(file);
    }
    return file === entry;
  });
}

// True when the frontend slice could see a difference.
export function needsFrontendCheck(files) {
  if (!Array.isArray(files) || files.length === 0) return true;
  return files.some((file) => {
    if (matchesRead(file)) return true;
    if (file.startsWith("apps/desktop-tauri/src-tauri/")) return false;
    if (file.startsWith("apps/desktop-tauri/")) return true;
    // Everything else in the repo is Rust, docs, CircleCI or release tooling.
    return false;
  });
}

function changedFiles(base, head) {
  const out = execFileSync("git", ["diff", "--name-only", "--no-renames", base, head], {
    encoding: "utf8",
  });
  return out.split("\n").filter(Boolean);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const [base, head] = process.argv.slice(2);
  let run = true;
  let reason = "";
  try {
    if (!base || !head) throw new Error("base or head SHA is missing");
    const files = changedFiles(base, head);
    run = needsFrontendCheck(files);
    reason = run
      ? `${files.length} changed files include frontend inputs`
      : `none of the ${files.length} changed files is a frontend input`;
  } catch (err) {
    run = true;
    reason = `could not list changed files, running the check: ${err.message}`;
  }
  console.error(`frontend-check scope: ${reason}`);
  console.log(`run=${run}`);
}
