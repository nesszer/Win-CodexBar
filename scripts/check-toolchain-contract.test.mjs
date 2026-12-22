import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { checkToolchainContract } from "./check-toolchain-contract.mjs";

const REAL_LINT = "bun lint --no-script --threads=4 --config=oxlint.config.ts src";

function packageJson(lint, devDependencies) {
  return JSON.stringify({
    name: "fixture",
    private: true,
    scripts: { prelint: "node scripts/require-bun.mjs", lint },
    devDependencies,
  }, null, 2) + "\n";
}

function goodPackageJson() {
  return packageJson(REAL_LINT, { oxlint: "1.0.0", "@oxlint/plugins": "1.0.0" });
}

function workflowWith(withLines) {
  return [
    "name: frontend-check",
    "on: pull_request",
    "jobs:",
    "  frontend:",
    "    runs-on: ubuntu-latest",
    "    steps:",
    "      - uses: actions/checkout@v4",
    "      - name: Setup Bun",
    "        uses: oven-sh/setup-bun@v2",
    "        with:",
    withLines,
    "      - name: Run local-check ci-frontend slice",
    "        run: ./scripts/local-check.ps1 -Slice ci-frontend",
    "",
  ].join("\n");
}

function goodWorkflow() {
  return workflowWith("          bun-version-file: .bun-version");
}

// Builds a fixture in a temp dir. Overrides map a relative path to file content;
// null deletes the default file. Returns the checker output and removes the dir.
function check(overrides = {}) {
  const defaults = {
    ".bun-version": "1.5.0\n",
    "scripts/circleci-pinned-bun.sha256": "a".repeat(64) + "  bun-v1.5.0/bun-windows-x64.zip\n",
    "apps/desktop-tauri/package.json": goodPackageJson(),
    ".github/workflows/frontend-check.yml": goodWorkflow(),
  };
  const files = { ...defaults, ...overrides };
  const root = mkdtempSync(path.join(tmpdir(), "toolchain-"));
  try {
    for (const [rel, content] of Object.entries(files)) {
      if (content === null) continue;
      const full = path.join(root, rel);
      mkdirSync(path.dirname(full), { recursive: true });
      writeFileSync(full, content);
    }
    return checkToolchainContract(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function hasRule(violations, tag) {
  return violations.some((line) => line.startsWith("[" + tag + "]"));
}

function assertRule(overrides, tag) {
  const violations = check(overrides);
  assert.ok(hasRule(violations, tag), "expected rule " + tag + ", got: " + JSON.stringify(violations));
}

test("good fixture passes", () => {
  assert.deepEqual(check({}), []);
});

test("[a] missing .bun-version fails", () => {
  assertRule({ ".bun-version": null }, "a");
});

test("[a] .bun-version 1.4.4 fails", () => {
  assertRule({ ".bun-version": "1.4.4\n" }, "a");
});

test("[a] .bun-version latest fails", () => {
  assertRule({ ".bun-version": "latest\n" }, "a");
});

test("[b] prettier in devDependencies fails", () => {
  assertRule(
    {
      "apps/desktop-tauri/package.json": packageJson(REAL_LINT, {
        oxlint: "1.0.0",
        "@oxlint/plugins": "1.0.0",
        prettier: "3.0.0",
      }),
    },
    "b",
  );
});

test("[b] eslint.config.js file fails", () => {
  assertRule({ "eslint.config.js": "export default [];\n" }, "b");
});

test("[b] .prettierrc.json file fails", () => {
  assertRule({ ".prettierrc.json": "{}\n" }, "b");
});

test("[b] config file under node_modules is ignored", () => {
  assert.deepEqual(check({ "node_modules/x/.eslintrc": "{}\n" }), []);
});

test("[c] lint script with plain oxlint src fails", () => {
  assertRule({ "apps/desktop-tauri/package.json": packageJson("oxlint src", {}) }, "c");
});

test("[c] --threads=8 fails", () => {
  assertRule(
    {
      "apps/desktop-tauri/package.json": packageJson(
        "bun lint --no-script --threads=8 --config=oxlint.config.ts src",
        {},
      ),
    },
    "c",
  );
});

test("[c] lint script without --threads fails", () => {
  assertRule(
    {
      "apps/desktop-tauri/package.json": packageJson(
        "bun lint --no-script --config=oxlint.config.ts src",
        {},
      ),
    },
    "c",
  );
});

test("[c] lint script without --config fails", () => {
  assertRule(
    {
      "apps/desktop-tauri/package.json": packageJson("bun lint --no-script --threads=4 src", {}),
    },
    "c",
  );
});

test("[c] removing the prelint guard fails", () => {
  const data = JSON.parse(goodPackageJson());
  delete data.scripts.prelint;
  assertRule({ "apps/desktop-tauri/package.json": JSON.stringify(data) }, "c");
});

test("[d] quoted PowerShell arguments and flags before the path are seen", () => {
  assertRule({ "scripts/x.ps1": 'Invoke-Step "L" "pnpm" @("--dir", "apps/desktop-tauri", "exec", "oxlint", "src")\n' }, "d");
  assertRule({ "scripts/x.ps1": 'Invoke-Step "L" "bun" @("lint", "src")\n' }, "d");
  assertRule({ "scripts/x.sh": "pnpm exec oxlint --config=oxlint.config.ts src\n" }, "d");
});

test("[d] the approved lint command passes in a script", () => {
  assert.deepEqual(check({ "scripts/x.sh": REAL_LINT + "\ncp apps/desktop-tauri/oxlint.config.ts .\n" }), []);
});

test("[d] shell script running oxlint src fails", () => {
  assertRule({ "scripts/x.sh": "#!/usr/bin/env bash\noxlint src\n" }, "d");
});

test("[d] CircleCI bun lint without --threads fails", () => {
  assertRule({ ".circleci/config.yml": "steps:\n  - run: bun lint src\n" }, "d");
});

test("[e] setup-bun with bun-version latest fails", () => {
  assertRule(
    { ".github/workflows/frontend-check.yml": workflowWith("          bun-version: latest") },
    "e",
  );
});

test("[e] setup-bun with no version fails", () => {
  assertRule(
    { ".github/workflows/frontend-check.yml": workflowWith("          cache: true") },
    "e",
  );
});

test("[f] workflow running pnpm lint without setup-bun fails", () => {
  assertRule(
    {
      ".github/workflows/frontend-check.yml":
        "name: x\non: push\njobs:\n  lint:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - run: pnpm --dir apps/desktop-tauri run lint\n",
    },
    "f",
  );
});

test("[f] pnpm lint without run, with a directory option, needs setup-bun", () => {
  for (const command of ["pnpm --dir apps/desktop-tauri lint", "pnpm -C apps/desktop-tauri lint"]) {
    assertRule(
      {
        ".github/workflows/frontend-check.yml":
          "name: x\non: push\njobs:\n  lint:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - run: " + command + "\n",
      },
      "f",
    );
  }
});

test("[a] a new Bun pin without its Windows checksum fails", () => {
  assertRule({ ".bun-version": "1.5.1\n" }, "a");
  assertRule({ "scripts/circleci-pinned-bun.sha256": null }, "a");
});

test("[e] inline comments after pinned Bun inputs are accepted", () => {
  for (const input of [
    "bun-version-file: .bun-version # shared pin",
    'bun-version-file: ".bun-version" # shared pin',
    'bun-version: "1.5.0" # shared pin',
    "bun-version: 1.5.0 # shared pin",
  ]) {
    assert.deepEqual(check({ ".github/workflows/frontend-check.yml": workflowWith("          " + input) }), [], input);
  }
});

test("[e] a comment does not hide an unpinned version", () => {
  for (const input of ["bun-version: latest # 1.5.0", 'bun-version: "1.5.0 # x"']) {
    assertRule({ ".github/workflows/frontend-check.yml": workflowWith("          " + input) }, "e");
  }
});

test("[f] setup-bun in another job does not cover the lint job", () => {
  const lintJob = [
    "  lint:",
    "    runs-on: ubuntu-latest",
    "    steps:",
    "      - run: pnpm --dir apps/desktop-tauri run lint",
    "",
  ].join("\n");
  assertRule({ ".github/workflows/frontend-check.yml": goodWorkflow() + lintJob }, "f");
});

test("real repo passes the contract", () => {
  const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  assert.deepEqual(checkToolchainContract(repoRoot), []);
});
