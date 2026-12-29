// Decides whether a change needs the frontend check (.github/workflows/frontend-check.yml).
// The check runs on a paid Blacksmith Linux runner with a limited allowance, so it
// skips changes that cannot affect the frontend slice. Anything not clearly
// unrelated runs the check, and every error fails open.
//
//   node .github/scripts/frontend-check-scope.mjs <base-sha> <head-sha>
//     The two arguments are a base commit and a head commit. The script prints
//     "run=true" or "run=false" (GitHub step output format) and why. With
//     "run=true" it also prints "key=<sha256>" of the frontend inputs in the head commit.

import { createHash } from "node:crypto";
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

// The slice reads these too, but on their own they don't start it (precheck and the
// Rust checks cover them). They only change the key, so a pass is never reused after
// one of them changed: the locale key list (check-locale) and the GPUI manifest and
// vendored crates (notices:check reads cargo metadata and licence files). So does any
// .gitattributes, because it can change the bytes git checks out.
const KEY_ONLY_READS = [
  "rust/src/locale.rs",
  "apps/desktop-gpui/Cargo.toml",
  "apps/desktop-gpui/vendor/",
  "vendor/",
];

function isKeyInput(file) {
  return (
    needsFrontendCheck([file]) ||
    file.split("/").at(-1) === ".gitattributes" ||
    KEY_ONLY_READS.some((read) => (read.endsWith("/") ? file.startsWith(read) : file === read))
  );
}

// SHA-256 over mode, blob id and path of every frontend input in a commit.
export function inputsKey(commit) {
  const out = execFileSync("git", ["ls-tree", "-r", "-z", "--full-tree", commit], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const entries = out
    .split("\0")
    .filter((entry) => entry && isKeyInput(entry.slice(entry.indexOf("\t") + 1)));
  if (entries.length === 0) throw new Error(`no frontend input in ${commit}`);
  return createHash("sha256").update(entries.join("\0")).digest("hex");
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
  let listed = false;
  let reason = "";
  try {
    if (!base || !head) throw new Error("base or head SHA is missing");
    const files = changedFiles(base, head);
    listed = true;
    run = needsFrontendCheck(files);
    reason = run
      ? `${files.length} changed files include frontend inputs`
      : `none of the ${files.length} changed files is a frontend input`;
  } catch (err) {
    run = true;
    reason = `could not list changed files, running the check: ${err.message}`;
  }
  let key = "";
  if (listed && run) {
    try {
      key = inputsKey(head);
    } catch (err) {
      console.error(`frontend-check scope: no input key: ${err.message}`);
    }
  }
  console.error(`frontend-check scope: ${reason}`);
  console.log(`run=${run}`);
  if (key) console.log(`key=${key}`);
}
