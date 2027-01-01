// Done checks for the dependency security alerts and #1468 redaction PR.
// Exercises Sentry's own globFiles/createUploadFilter code, not glob directly.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const desktopDir = join(root, 'apps', 'desktop-tauri');
const desktopRequire = createRequire(join(desktopDir, 'package.json'));
const vitePluginPkgPath = desktopRequire.resolve('@sentry/vite-plugin/package.json');
const vitePluginRequire = createRequire(vitePluginPkgPath);
const bundlerPkgPath = vitePluginRequire.resolve('@sentry/bundler-plugins/package.json');
const bundlerDir = dirname(bundlerPkgPath);
const bundlerRequire = createRequire(bundlerPkgPath);

const versionParts = (version) => version.split('.').slice(0, 3).map(Number);
const atLeast = (version, minimum) => {
  const a = versionParts(version);
  const b = versionParts(minimum);
  for (let i = 0; i < 3; i++) {
    if (a[i] !== b[i]) return a[i] > b[i];
  }
  return true;
};

test('workspace pins and resolved packages satisfy the security alerts', () => {
  const workspace = readFileSync(join(desktopDir, 'pnpm-workspace.yaml'), 'utf8');
  assert.match(workspace, /^minimumReleaseAge:\s*1440\s*$/m);
  assert.match(workspace, /^\s*'?glob>minimatch'?:\s*'?>=\s*11\.0\.25'?\s*$/m);
  assert.match(
    workspace,
    /^\s*'?@sentry\/bundler-plugins>glob'?:\s*'?15\.0\.15'?\s*$/m,
  );

  const globPkgPath = bundlerRequire.resolve('glob/package.json');
  const globVersion = JSON.parse(readFileSync(globPkgPath, 'utf8')).version;
  assert.ok(atLeast(globVersion, '15.0.5'), `glob ${globVersion} is below 15.0.5`);
  assert.equal(globVersion, '15.0.15', `glob resolves to ${globVersion}, expected 15.0.15`);

  const globRequire = createRequire(globPkgPath);
  const minimatchPkgPath = globRequire.resolve('minimatch/package.json');
  const minimatchVersion = JSON.parse(readFileSync(minimatchPkgPath, 'utf8')).version;
  assert.ok(
    atLeast(minimatchVersion, '11.0.25'),
    `minimatch ${minimatchVersion} is below 11.0.25`,
  );

  const lock = readFileSync(join(desktopDir, 'pnpm-lock.yaml'), 'utf8');
  assert.match(lock, /^\s+'?glob@15\.0\.15'?:/m);
});

test('Sentry globFiles and createUploadFilter work with sourcemaps assets and ignore', async () => {
  const core = await import(pathToFileURL(join(bundlerDir, 'build/esm/core/index.js')).href);
  const { createUploadFilter } = await import(
    pathToFileURL(join(bundlerDir, 'build/esm/core/upload-filter.js')).href
  );

  const temp = mkdtempSync(join(tmpdir(), 'codexbar-done-sec-'));
  const originalCwd = process.cwd();
  try {
    mkdirSync(join(temp, 'nested'), { recursive: true });
    mkdirSync(join(temp, 'ignored'), { recursive: true });
    writeFileSync(join(temp, 'app.js.map'), '{}');
    writeFileSync(join(temp, 'nested', 'chunk.js.map'), '{}');
    writeFileSync(join(temp, 'ignored', 'skip.js.map'), '{}');

    const found = await core.globFiles('**/*.map', {
      cwd: temp,
      ignore: ['ignored/**'],
    });
    const foundRelative = found
      .map((filePath) => relative(temp, filePath).split(sep).join('/'))
      .sort();
    assert.deepEqual(foundRelative, ['app.js.map', 'nested/chunk.js.map']);

    process.chdir(temp);
    const shouldUpload = createUploadFilter({
      sourcemaps: {
        assets: ['**/*.map'],
        ignore: ['ignored/**'],
      },
    });
    assert.equal(shouldUpload('app.js.map'), true);
    assert.equal(shouldUpload('nested/chunk.js.map'), true);
    assert.equal(shouldUpload('ignored/skip.js.map'), false);
  } finally {
    process.chdir(originalCwd);
    rmSync(temp, { recursive: true, force: true });
  }
});
