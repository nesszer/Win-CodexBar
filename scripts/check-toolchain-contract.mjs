#!/usr/bin/env node
// Mechanical toolchain contract for the Bun 1.5 frontend lint setup.
// Plain Node ESM, node: builtins only, Node 20 compatible.

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const BANNED_DEPENDENCIES = new Set([
  "prettier",
  "eslint",
  "@biomejs/biome",
  "dprint",
  "standard",
  "xo",
]);

const BANNED_BASENAME = /^(\.prettierrc.*|prettier\.config\..+|\.eslintrc.*|eslint\.config\..+|biome\.json.*|dprint\.json|\.dprint\.json)$/;

const SKIP_DIRS = new Set(["node_modules", "target", ".git"]);

function toPosix(relativePath) {
  return relativePath.split(path.sep).join("/");
}

function readText(filePath) {
  return readFileSync(filePath, "utf8");
}

function splitLines(text) {
  return text.split(/\r?\n/);
}

function isCommentLine(line) {
  return line.trim().startsWith("#");
}

function indentOf(line) {
  return line.match(/^\s*/)[0].length;
}

// Value of a one-line YAML scalar: quotes removed, trailing comment dropped.
function yamlScalar(raw) {
  const text = raw.trim();
  const quoted = text.match(/^(["'])(.*?)\1\s*(?:\s#.*)?$/);
  return quoted ? quoted[2] : text.replace(/(^|\s+)#.*$/, "");
}

// Splits a workflow into its jobs, because each job runs on its own machine.
function workflowJobs(lines) {
  const jobsLine = lines.findIndex((line) => /^jobs:\s*(#.*)?$/.test(line));
  if (jobsLine === -1) return [];
  const jobs = [];
  let jobIndent = null;
  for (const line of lines.slice(jobsLine + 1)) {
    if (line.trim() === "" || isCommentLine(line)) continue;
    const indent = indentOf(line);
    if (indent === 0) break;
    jobIndent ??= indent;
    if (indent === jobIndent) {
      jobs.push({ name: line.trim().replace(/:.*$/, ""), lines: [] });
    } else {
      jobs.at(-1).lines.push(line);
    }
  }
  return jobs;
}

function listWorkflowFiles(root) {
  const dir = path.join(root, ".github", "workflows");
  if (!existsSync(dir)) return [];
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
  return entries
    .filter((entry) => entry.isFile() && /\.(ya?ml)$/.test(entry.name))
    .map((entry) => entry.name)
    .sort()
    .map((name) => path.join(dir, name));
}

function listTopLevelScripts(root, extensions) {
  const dir = path.join(root, "scripts");
  if (!existsSync(dir)) return [];
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
  return entries
    .filter((entry) => entry.isFile() && extensions.some((ext) => entry.name.endsWith(ext)))
    .map((entry) => entry.name)
    .sort()
    .map((name) => path.join(dir, name));
}

function checkBunVersion(root, violations) {
  const rel = ".bun-version";
  const full = path.join(root, rel);
  if (!existsSync(full) || !statSync(full).isFile()) {
    violations.push(`[a] ${rel}: required file is missing`);
    return;
  }
  const text = readText(full);
  if (!/^\d+\.\d+\.\d+\r?\n?$/.test(text)) {
    violations.push(`[a] ${rel}: must contain exactly one N.N.N version`);
    return;
  }
  const [major, minor, patch] = text.trim().split(".").map(Number);
  const atLeast = major > 1 || (major === 1 && (minor > 5 || (minor === 5 && patch >= 0)));
  if (!atLeast) {
    violations.push(`[a] ${rel}: version ${text.trim()} must be >= 1.5.0`);
  }
  // PR checks never download the Windows zip, so catch a stale checksum here.
  const shaRel = "scripts/circleci-pinned-bun.sha256";
  const shaFull = path.join(root, shaRel);
  const entry = `bun-v${text.trim()}/bun-windows-x64.zip`;
  const pinned = existsSync(shaFull) ? splitLines(readText(shaFull)) : [];
  if (!pinned.some((line) => /^[0-9a-f]{64}\s/.test(line) && line.slice(64).trim() === entry)) {
    violations.push(`[a] ${shaRel}: needs a SHA-256 entry for ${entry}`);
  }
}

function checkDependencies(root, violations) {
  const walk = (dir) => {
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        if (SKIP_DIRS.has(entry.name)) continue;
        walk(full);
        continue;
      }
      if (!entry.isFile()) continue;
      const rel = toPosix(path.relative(root, full));
      if (BANNED_BASENAME.test(entry.name)) {
        violations.push(`[b] ${rel}: banned formatter/linter config file`);
      }
      if (entry.name !== "package.json") continue;
      let data;
      try {
        data = JSON.parse(readText(full));
      } catch {
        violations.push(`[b] ${rel}: invalid JSON`);
        continue;
      }
      if (!data || typeof data !== "object") continue;
      for (const section of [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
      ]) {
        const deps = data[section];
        if (!deps || typeof deps !== "object" || Array.isArray(deps)) continue;
        for (const name of Object.keys(deps)) {
          if (BANNED_DEPENDENCIES.has(name)) {
            violations.push(`[b] ${rel}: banned dependency ${name} in ${section}`);
          }
        }
      }
    }
  };
  walk(root);
}

function checkLintScript(root, violations) {
  const rel = "apps/desktop-tauri/package.json";
  const full = path.join(root, rel);
  if (!existsSync(full) || !statSync(full).isFile()) {
    violations.push(`[c] ${rel}: required file is missing`);
    return;
  }
  let data;
  try {
    data = JSON.parse(readText(full));
  } catch {
    violations.push(`[c] ${rel}: invalid JSON`);
    return;
  }
  // Without this guard, an older Bun runs the lint script again without end.
  if (data?.scripts?.prelint !== "node scripts/require-bun.mjs") {
    violations.push(`[c] ${rel}: scripts.prelint must be "node scripts/require-bun.mjs"`);
  }
  const lint = data?.scripts?.lint;
  if (typeof lint !== "string") {
    violations.push(`[c] ${rel}: scripts.lint is missing`);
    return;
  }
  if (!lint.startsWith("bun lint --no-script ")) {
    violations.push(`[c] ${rel}: scripts.lint must start with "bun lint --no-script "`);
  }
  const threads = lint.match(/--threads=(\d+)/);
  if (!threads) {
    violations.push(`[c] ${rel}: scripts.lint must contain --threads=<1-4>`);
  } else {
    const value = Number(threads[1]);
    if (value < 1 || value > 4) {
      violations.push(`[c] ${rel}: --threads=${threads[1]} must be between 1 and 4`);
    }
  }
  if (!/--config=\S/.test(lint)) {
    violations.push(`[c] ${rel}: scripts.lint must contain --config=<path>`);
  }
}

function checkLintInvocations(root, violations) {
  const files = [
    ...listWorkflowFiles(root),
    path.join(root, ".circleci", "config.yml"),
    ...listTopLevelScripts(root, [".ps1", ".sh"]),
  ];
  for (const full of files) {
    if (!existsSync(full) || !statSync(full).isFile()) continue;
    const rel = toPosix(path.relative(root, full));
    const lines = splitLines(readText(full));
    for (let i = 0; i < lines.length; i += 1) {
      if (isCommentLine(lines[i])) continue;
      // local-check.ps1 passes arguments as quoted arrays: "bun" @("lint", "src").
      const line = lines[i].replace(/["',@()]+/g, " ");
      if (/\boxlint\b(?!\.config)[^;&|]*\s(src|\.)(?=$|[\s;&|])/.test(line)) {
        violations.push(`[d] ${rel}:${i + 1}: oxlint must not be invoked with src or .`);
      }
      if (/\bbun(\.exe)?\s+lint\b/.test(line) && !line.includes("--threads=")) {
        violations.push(`[d] ${rel}:${i + 1}: bun lint must pass --threads=`);
      }
    }
  }
}

function findStepBlock(lines, usesIndex) {
  const usesLine = lines[usesIndex];
  const usesColumn = usesLine.search(/uses:/);
  let start = -1;
  for (let i = usesIndex; i >= 0; i -= 1) {
    const trimmed = lines[i].trim();
    if (trimmed.startsWith("- ") && indentOf(lines[i]) <= usesColumn) {
      start = i;
      break;
    }
  }
  if (start === -1) return null;
  const startIndent = indentOf(lines[start]);
  let end = lines.length;
  for (let i = start + 1; i < lines.length; i += 1) {
    const trimmed = lines[i].trim();
    if (trimmed === "" || trimmed.startsWith("#")) continue;
    if (indentOf(lines[i]) <= startIndent) {
      end = i;
      break;
    }
  }
  return { start, end };
}

function checkSetupBunVersions(root, violations) {
  for (const full of listWorkflowFiles(root)) {
    const rel = toPosix(path.relative(root, full));
    const lines = splitLines(readText(full));
    for (let i = 0; i < lines.length; i += 1) {
      if (isCommentLine(lines[i])) continue;
      if (!/uses:\s*['"]?oven-sh\/setup-bun@/.test(lines[i])) continue;
      const block = findStepBlock(lines, i);
      if (!block) {
        violations.push(`[e] ${rel}:${i + 1}: setup-bun step block not found`);
        continue;
      }
      let hasVersionFile = false;
      let hasExactVersion = false;
      let badVersion = null;
      for (let j = block.start; j < block.end; j += 1) {
        const line = lines[j];
        if (isCommentLine(line)) continue;
        const trimmed = line.trim();
        const fileMatch = trimmed.match(/^bun-version-file:\s*(.+)$/);
        if (fileMatch && yamlScalar(fileMatch[1]) === ".bun-version") hasVersionFile = true;
        const versionMatch = trimmed.match(/^bun-version:\s*(.+)$/);
        if (versionMatch) {
          const value = yamlScalar(versionMatch[1]);
          if (/^\d+\.\d+\.\d+$/.test(value)) {
            hasExactVersion = true;
          } else {
            badVersion = value;
          }
        }
      }
      if (badVersion !== null) {
        violations.push(
          `[e] ${rel}:${i + 1}: setup-bun bun-version "${badVersion}" must be an exact N.N.N version`,
        );
      } else if (!hasVersionFile && !hasExactVersion) {
        violations.push(
          `[e] ${rel}:${i + 1}: setup-bun must pin bun-version-file: .bun-version or an exact N.N.N bun-version`,
        );
      }
    }
  }
}

function checkWorkflowsRunningLint(root, violations) {
  for (const full of listWorkflowFiles(root)) {
    const rel = toPosix(path.relative(root, full));
    for (const job of workflowJobs(splitLines(readText(full)))) {
      let runsFrontendLint = false;
      let hasSetupBun = false;
      for (const line of job.lines) {
        if (/uses:\s*['"]?oven-sh\/setup-bun@/.test(line)) hasSetupBun = true;
        if (
          /\bpnpm(\.cmd)?(\s+(--dir|-C|--filter|-F)(\s+|=)\S+|\s+-\S+)*\s+(run\s+)?lint(?![\w:.-])/.test(line) ||
          /\bbun(\.exe)?\s+lint\b/.test(line) ||
          (line.includes("local-check.ps1") &&
            !/-Slice\s+['"]?ci-(rust-checks|tests-a|tests-b)\b/.test(line))
        ) {
          runsFrontendLint = true;
        }
      }
      if (runsFrontendLint && !hasSetupBun) {
        violations.push(`[f] ${rel}: job ${job.name} runs frontend lint without oven-sh/setup-bun`);
      }
    }
  }
}

export function checkToolchainContract(root) {
  const violations = [];
  const resolvedRoot = path.resolve(root);
  checkBunVersion(resolvedRoot, violations);
  checkDependencies(resolvedRoot, violations);
  checkLintScript(resolvedRoot, violations);
  checkLintInvocations(resolvedRoot, violations);
  checkSetupBunVersions(resolvedRoot, violations);
  checkWorkflowsRunningLint(resolvedRoot, violations);
  return violations;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const scriptDir = path.dirname(fileURLToPath(import.meta.url));
  const root = path.dirname(scriptDir);
  const violations = checkToolchainContract(root);
  if (violations.length > 0) {
    for (const violation of violations) console.log(violation);
    process.exitCode = 1;
  } else {
    console.log("toolchain contract OK");
  }
}
