// Checks for the split unsigned release workflow (.github/workflows/unsigned-release-build.yml).
// Reads the workflow text only; no YAML package. Jobs are found by what they run, not by name.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const readRepo = (p) => readFileSync(join(root, p), 'utf8');
const workflow = readRepo('.github/workflows/unsigned-release-build.yml');
// Comment lines are dropped so that a comment cannot satisfy a check.
const codeLines = workflow.split(/\r?\n/).filter((l) => !/^\s*#/.test(l));
const indentOf = (l) => l.match(/^ */)[0].length;
const SENTRY_KEYS = ['SENTRY_AUTH_TOKEN', 'CODEXBAR_SENTRY_DSN', 'VITE_SENTRY_DSN', 'SENTRY_ORG',
  'SENTRY_PROJECT', 'SENTRY_DESKTOP_PROJECT', 'SENTRY_RELEASE'];
const SENTRY_TEXT = /SENTRY|VITE_SENTRY|CODEXBAR_SENTRY/;

// Lines under a column-0 key such as "on:" or "jobs:".
function block(lines, header) {
  const i = lines.findIndex((l) => l === header);
  if (i < 0) return [];
  const out = [];
  for (let j = i + 1; j < lines.length; j++) {
    if (lines[j].trim() !== '' && indentOf(lines[j]) === 0) break;
    out.push(lines[j]);
  }
  return out;
}

// Job ids are the 2-space keys under "jobs:".
function splitJobs(lines) {
  const jobs = {};
  let current = null;
  for (const l of lines) {
    const m = l.match(/^  ([A-Za-z0-9_-]+):\s*$/);
    if (m) { current = m[1]; jobs[current] = []; continue; }
    if (current) jobs[current].push(l);
  }
  return jobs;
}

// Steps start with "      - " (six spaces, dash).
function stepsOf(jobLines) {
  const steps = [];
  let cur = null;
  for (const l of jobLines) {
    if (/^      -( |$)/.test(l)) { cur = [l]; steps.push(cur); } else if (cur) cur.push(l);
  }
  return steps.map((s) => s.join('\n'));
}

function needsOf(jobLines) {
  const i = jobLines.findIndex((l) => /^    needs:/.test(l));
  if (i < 0) return [];
  const inline = jobLines[i].replace(/^    needs:\s*/, '').trim();
  if (inline) return inline.replace(/^\[|\]$/g, '').split(',').map((s) => s.trim()).filter(Boolean);
  const out = [];
  for (let j = i + 1; j < jobLines.length && /^      - /.test(jobLines[j]); j++) {
    out.push(jobLines[j].replace(/^      - /, '').trim());
  }
  return out;
}

const unquote = (v) => v.replace(/^'(.*)'$/, '$1').replace(/^"(.*)"$/, '$1');

// The env: mapping of one step text, as key -> raw value (still containing ${{ }}).
function envOf(text) {
  const ls = text.split('\n');
  const i = ls.findIndex((l) => /^\s*env:\s*$/.test(l));
  const env = {};
  if (i < 0) return env;
  for (let j = i + 1; j < ls.length; j++) {
    if (ls[j].trim() === '') continue;
    if (indentOf(ls[j]) <= indentOf(ls[i])) break;
    const m = ls[j].match(/^\s*([A-Za-z_][A-Za-z0-9_]*):\s*(.*)$/);
    if (m) env[m[1]] = unquote(m[2].trim());
  }
  return env;
}

// Evaluates one ${{ }} expression as JavaScript, with fake contexts.
function evalExpr(expr, ctx) {
  const js = expr
    .replace(/\bformat\(/g, 'ctx.format(')
    .replace(/\b(inputs|vars|secrets|matrix|needs|steps|github|env)\./g, 'ctx.$1.');
  return Function('ctx', 'return (' + js + ');')(ctx);
}

function render(value, ctx) {
  return value.replace(/\$\{\{\s*(.*?)\s*\}\}/g, (_, e) => String(evalExpr(e, ctx) ?? ''));
}

const SHA = 'a'.repeat(40);
function makeCtx({ errorReporting, part = 'tauri', tag = 'v1.2.3' }) {
  const outputs = { tag, sha: SHA, version: tag.slice(1) };
  return {
    inputs: { tag, sha: SHA, error_reporting: errorReporting },
    vars: { SENTRY_DSN_DESKTOP: 'desktop-dsn', SENTRY_DSN_FRONTEND: 'web-dsn' },
    secrets: { SENTRY_AUTH_TOKEN: 'token-value' },
    matrix: { part },
    needs: new Proxy({}, { get: () => ({ outputs, result: 'success' }) }),
    steps: new Proxy({}, { get: () => ({ outputs }) }),
    github: {},
    env: {},
    format: (tpl, ...args) => tpl.replace(/\{(\d+)\}/g, (_, i) => String(args[Number(i)])),
  };
}

const jobs = splitJobs(block(codeLines, 'jobs:'));
const jobText = (id) => jobs[id].join('\n');
const findJob = (pred) => Object.keys(jobs).filter((id) => pred(jobText(id), id));
const firstIds = findJob((t) => t.includes('merge-base --is-ancestor') && t.includes('release-preflight.ps1'));
const buildIds = findJob((t) => t.includes('-BuildPart') && t.includes('matrix.part'));
const packIds = findJob((t) => t.includes('-BuildPart Package'));
const first = firstIds[0];
const build = buildIds[0];
const pack = packIds[0];
const isUpload = (s) => /uses:\s*actions\/upload-artifact/.test(s);
const isDownload = (s) => /uses:\s*actions\/download-artifact/.test(s);
const isCheckout = (s) => /uses:\s*actions\/checkout/.test(s);
const stepLine = (s, key) => {
  const m = s.match(new RegExp('^\\s+' + key + ':\\s*(.+?)\\s*$', 'm'));
  return m ? unquote(m[1]) : null;
};
const matrixParts = () => {
  const m = jobText(build).match(/part:\s*\[([^\]]*)\]/);
  return m ? m[1].split(',').map((s) => s.trim()) : [];
};

test('the workflow has one first job, one build job and one packaging job', () => {
  assert.equal(firstIds.length, 1, 'exactly one job runs the tag, SHA and preflight checks');
  assert.equal(buildIds.length, 1, 'one build job with a part matrix');
  assert.equal(packIds.length, 1, 'exactly one packaging job runs -BuildPart Package');
});

test('the workflow runs only on workflow_dispatch', () => {
  const events = block(codeLines, 'on:').filter((l) => /^  [a-z_]+:\s*$/.test(l)).map((l) => l.trim().replace(':', ''));
  assert.deepEqual(events, ['workflow_dispatch']);
});

test('the token permission is contents: read and nothing writes', () => {
  assert.deepEqual(block(codeLines, 'permissions:').map((l) => l.trim()).filter(Boolean), ['contents: read']);
  assert.doesNotMatch(codeLines.join('\n'), /:\s*write\b/);
});

test('every uses: line is an actions/* action and nothing caches', () => {
  const uses = [...codeLines.join('\n').matchAll(/uses:\s*(\S+)/g)].map((m) => m[1]);
  assert.ok(uses.length > 0);
  for (const u of uses) assert.match(u, /^actions\//, 'uses ' + u);
  assert.doesNotMatch(codeLines.join('\n'), /actions\/cache|^\s*cache:|cache-dependency-path|rust-cache|Swatinem/m);
});

test('the tag, SHA, merge-base and preflight checks sit in a job with no needs', () => {
  const t = jobText(first);
  assert.match(t, /Only canonical vX\.Y\.Z tags/);
  assert.match(t, /merge-base --is-ancestor/);
  assert.match(t, /release-preflight\.ps1/);
  assert.deepEqual(needsOf(jobs[first]), []);
  assert.match(t, /^    outputs:\s*$/m);
  assert.match(t, /^      sha:/m);
});

test('the first job refuses a SHA whose scripts lack -BuildPart, with a clear message', () => {
  const t = jobText(first);
  assert.match(t, /git\s+(grep|show)/);
  assert.match(t, /windows-release-build\.ps1/);
  assert.match(t, /circleci-release-build\.ps1/);
  assert.match(t, /git grep [^\n]*'\$BuildPart' \$sha/);
  assert.match(t, /throw "Commit \$sha is older than the split release build/);
});

test('the build job needs the first job; the packaging job needs the first job and the build job', () => {
  assert.deepEqual(needsOf(jobs[build]), [first]);
  assert.deepEqual([...needsOf(jobs[pack])].sort(), [first, build].sort());
});

test('the build matrix is exactly tauri, gpui and cli with fail-fast false on windows-latest', () => {
  assert.deepEqual(matrixParts(), ['tauri', 'gpui', 'cli']);
  assert.match(jobText(build), /fail-fast:\s*false/);
  assert.match(jobText(build), /runs-on:\s*windows-latest/);
});

test('the build and packaging checkouts use the sha output of the first job', () => {
  const ref = new RegExp('ref:\\s*\\$\\{\\{\\s*needs\\.' + first + '\\.outputs\\.sha\\s*\\}\\}');
  for (const id of [build, pack]) {
    const checkouts = stepsOf(jobs[id]).filter(isCheckout);
    assert.ok(checkouts.length > 0, id + ' checks out code');
    for (const c of checkouts) assert.match(c, ref, id + ' checkout ref');
  }
});

test('env of the build job carries Sentry values only for the parts that need them, and only when error_reporting is on', () => {
  const expectSet = {
    tauri: ['SENTRY_AUTH_TOKEN', 'CODEXBAR_SENTRY_DSN', 'VITE_SENTRY_DSN', 'SENTRY_ORG', 'SENTRY_PROJECT', 'SENTRY_DESKTOP_PROJECT', 'SENTRY_RELEASE'],
    gpui: ['SENTRY_AUTH_TOKEN', 'CODEXBAR_SENTRY_DSN', 'SENTRY_ORG', 'SENTRY_DESKTOP_PROJECT'],
    cli: [],
  };
  const effective = (part, errorReporting) => {
    const ctx = makeCtx({ errorReporting, part });
    const merged = {};
    for (const step of stepsOf(jobs[build])) {
      for (const [k, v] of Object.entries(envOf(step))) merged[k] = render(v, ctx);
    }
    return merged;
  };
  for (const part of matrixParts()) {
    const on = effective(part, true);
    for (const key of SENTRY_KEYS) {
      const want = expectSet[part].includes(key);
      assert.equal(on[key] !== undefined && on[key] !== '', want, part + ' on ' + key);
    }
    if (part === 'tauri' || part === 'gpui') {
      assert.equal(on.SENTRY_AUTH_TOKEN, 'token-value');
      assert.equal(on.CODEXBAR_SENTRY_DSN, 'desktop-dsn');
    }
    if (part === 'tauri') assert.equal(on.VITE_SENTRY_DSN, 'web-dsn');
    const off = effective(part, false);
    for (const key of SENTRY_KEYS) assert.equal(off[key] ?? '', '', part + ' off ' + key);
  }
});

test('no Sentry value reaches the packaging job, the workflow env or a job env', () => {
  const top = codeLines.slice(0, codeLines.indexOf('jobs:'));
  assert.doesNotMatch(top.join('\n'), SENTRY_TEXT);
  for (const id of Object.keys(jobs)) {
    const steps = stepsOf(jobs[id]);
    const head = jobs[id].slice(0, jobs[id].findIndex((l) => /^      -( |$)/.test(l)));
    assert.doesNotMatch(head.join('\n'), SENTRY_TEXT, id + ' job-level env');
  }
  assert.doesNotMatch(jobText(pack), SENTRY_TEXT);
});

test('the final artifact is codexbar-unsigned-<tag>, with -trial when error_reporting is off, path release-output', () => {
  const step = stepsOf(jobs[pack]).filter(isUpload).find((s) => stepLine(s, 'path') === 'release-output');
  assert.ok(step, 'packaging job uploads release-output');
  const name = stepLine(step, 'name');
  assert.equal(render(name, makeCtx({ errorReporting: true })), 'codexbar-unsigned-v1.2.3');
  assert.equal(render(name, makeCtx({ errorReporting: false })), 'codexbar-unsigned-v1.2.3-trial');
});

test('every artifact name in one run is different, with error_reporting on and off', () => {
  for (const errorReporting of [true, false]) {
    const names = [];
    for (const id of Object.keys(jobs)) {
      for (const step of stepsOf(jobs[id]).filter(isUpload)) {
        const raw = stepLine(step, 'name');
        const parts = id === build ? matrixParts() : [null];
        for (const part of parts) names.push(render(raw, makeCtx({ errorReporting, part: part || 'tauri' })));
      }
    }
    assert.equal(new Set(names).size, names.length, 'duplicate names: ' + names.join(', '));
  }
});

test('each part artifact uploaded by the build job is downloaded by the packaging job', () => {
  const downloads = stepsOf(jobs[pack]).filter(isDownload).map((s) => {
    const pattern = stepLine(s, 'pattern');
    return pattern ? new RegExp('^' + pattern.replace(/[.+^$()|[\]\\]/g, '\\$&').replace(/\*/g, '.*') + '$') : stepLine(s, 'name');
  });
  for (const part of matrixParts()) {
    const uploads = stepsOf(jobs[build]).filter(isUpload).filter((s) => !/failure\(\)/.test(s));
    assert.ok(uploads.length > 0);
    for (const s of uploads) {
      const name = render(stepLine(s, 'name'), makeCtx({ errorReporting: true, part }));
      const found = downloads.some((d) => (d instanceof RegExp ? d.test(name) : d === name));
      assert.ok(found, part + ' artifact ' + name + ' is downloaded by the packaging job');
    }
  }
});

test('the build job runs the part from the matrix and keeps its own failure logs', () => {
  const step = stepsOf(jobs[build]).find((s) => s.includes('-BuildPart '));
  const viaEnv = step.match(/-BuildPart \$env:(\w+)/);
  const value = viaEnv ? envOf(step)[viaEnv[1]] : step.match(/-BuildPart (\$\{\{.*?\}\})/)?.[1];
  for (const part of matrixParts()) assert.equal(render(value ?? '', makeCtx({ errorReporting: true, part })), part);
  assert.ok(stepsOf(jobs[build]).some((s) => isUpload(s) && /failure\(\)/.test(s)), 'failed build uploads its logs');
});

test('the docs describe the split build and the named download command', () => {
  const doc = (p) => readRepo(p).replace(/\s+/g, ' ');
  const release = doc('docs/release/ci-cd.md');
  assert.match(release, /gh run download <run-id> -n codexbar-unsigned-vX\.Y\.Z/);
  assert.match(release, /codexbar-unsigned-part-/);
  assert.match(release, /separate runners/);
  assert.match(doc('.github/CI.md'), /unsigned-release-build\.yml workflow builds the three programs[^.]*separate runners/);
  assert.match(doc('AGENTS.md'), /unsigned-release-build\.yml[^|]*\|[^|]*packaging job/);
});
