#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const TEST = /(?:^|\/)(?:tests?|__tests__|e2e)(?:\/|$)|(?:[._-](?:test|tests|spec)\.[^/]+$)|(?:_test\.go$)/i;
const SOURCE = /\.(?:[cm]?[jt]sx?|rs|go)$/i;
const COMMAND = /(?:^|\/)(?:scripts|\.github\/workflows|docs)(?:\/|$)|\.(?:sh|bash|ya?ml|md)$/i;
const COMMENT = /(?:\/\/|#|\/\*|\*)\s*discipline-allow:\s*([\w-]+)\s+(\S.*)/;
const RULES = {
  'test-fixed-sleep': ['Tests with a fake child and a short deadline', /\b(?:setTimeout|sleep|thread::sleep|tokio::time::sleep|time\.Sleep)\s*\(/],
  'test-wall-clock': ['Tests with a fake child and a short deadline', /\b(?:Date\.now\(\)|new Date\(\)|SystemTime::now\(\)|Instant::now\(\))/],
  'test-unreasoned-skip': ['goat-discipline: truthful verification', /\b(?:test|it|describe)\.(?:skip|only)\s*\(|#\[ignore(?:\s*\]|\s*\()/],
  'no-stub': ['Domain features and completion', /\b(?:todo!|unimplemented!)\s*\(\s*\)|\bthrow\s+(?:new\s+\w+\s*\()?\s*["'`]not implemented\b|\bTODO:\s*implement\b/i],
  'no-secret-dump': ['Never print process command lines or environments', /(?:^|[;&|]\s*)(?:\s*(?:sudo\s+)?(?:ps\s+(?:aux|-ef)\b|pgrep\s+-a\b|printenv\b|env\s*(?:$|[;&|])|cat\s+\/proc\/[^\s/]+\/(?:environ|cmdline)\b))/], // discipline-allow: no-secret-dump rule pattern definition
  'no-disk-rule-break': ['Worktrees, disk and caches', /(?:\bCARGO_INCREMENTAL\s*=\s*["']?1\b|\bincremental\s*=\s*true\b|\bRUSTC_WRAPPER\s*=|\bCARGO_TARGET_DIR\s*=|\bmktemp\s+-d\b.*\b(?:build|target)\b|--store-dir\b|\bnpm\s+install\b)/], // discipline-allow: no-disk-rule-break rule pattern definition
  'suppression-reason': ['GOAT quality ratchet: require-suppression-reason', /(?:eslint-disable(?:-next-line|-line)?|oxlint-disable(?:-next-line|-line)?|@ts-ignore|@ts-expect-error|#\[allow\(clippy::[^)]+\)\])/],
};

export function inspectLine(path, line, previous = '') {
  const isTest = TEST.test(path), source = SOURCE.test(path);
  const allow = [line, previous].map(s => s.match(COMMENT)).filter(Boolean);
  const out = [];
  for (const [id, [section, pattern]] of Object.entries(RULES)) {
    if (id.startsWith('test-') && !isTest) continue;
    if (id === 'no-stub' && (!source || isTest)) continue;
    if ((id === 'no-secret-dump' || id === 'no-disk-rule-break') && !COMMAND.test(path)) continue;
    if (id === 'suppression-reason' && !source) continue;
    if (!pattern.test(line) || allow.some(m => m[1] === id)) continue;
    if (id === 'test-wall-clock' && (!/assert|expect|assert_eq!|assert_ne!|require\.|t\.(?:Error|Fatal)/i.test(line) || /\b(?:clock|fakeClock|testClock)\b/i.test(line))) continue;
    if (id === 'test-unreasoned-skip' && /#\[ignore\s*=\s*"[^"\s][^"]*"\s*\]/.test(line)) continue;
    if (id === 'suppression-reason' && /(?:--|:)\s*\S.{2,}/.test(line.split(pattern)[1] || '')) continue;
    out.push({ id, section });
  }
  return out;
}

/**
 * The lines a change adds. A moved file is followed (rename detection, no rename limit), so only the lines added or changed
 * in it count: existing code is not re-checked when it moves (Stage 3 PR-6 moved 2400 web files).
 */
export function addedLines(range, cwd = process.cwd()) {
  const diff = execFileSync('git', ['-c', 'core.quotepath=false', '-c', 'diff.renameLimit=0', 'diff', '--find-renames', '--no-ext-diff', '-U0', ...range, '--'], { cwd, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, windowsHide: true });
  return parseDiff(diff);
}

export function parseDiff(diff) {
  const result = []; let path = '', number = 0;
  for (const line of diff.split('\n')) {
    if (line.startsWith('+++ b/')) path = line.slice(6);
    else if (line.startsWith('@@ ')) { const m = /\+(\d+)(?:,\d+)?/.exec(line); if (m) number = +m[1]; }
    else if (line.startsWith('+') && !line.startsWith('+++')) result.push({ path, line: number++, text: line.slice(1) });
    else if (line.startsWith(' ') && number) number++;
  }
  return result;
}

function main() {
  const args = process.argv.slice(2);
  const event = process.env.GITHUB_EVENT_NAME;
  const base = args[0] || process.env.DISCIPLINE_BASE || (event === 'pull_request' ? 'HEAD^1' : 'origin/goat2');
  const head = args[1] || 'HEAD';
  const range = args[0] || process.env.DISCIPLINE_BASE || event === 'pull_request' ? [base, head] : [`${base}...${head}`];
  const cache = new Map(); let count = 0;
  for (const item of addedLines(range)) {
    if (!cache.has(item.path)) {
      const content = execFileSync('git', ['show', `${head}:${item.path}`], { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 });
      cache.set(item.path, content.split('\n'));
    }
    const lines = cache.get(item.path);
    for (const finding of inspectLine(item.path, item.text, lines[item.line - 2] || '')) {
      console.error(`${item.path}:${item.line}: ${finding.id}: read AGENTS.md ${finding.section}; allow: // discipline-allow: ${finding.id} <reason>`);
      count++;
    }
  }
  console.log(`discipline: ${count} finding(s)`);
  if (count) process.exitCode = 1;
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try { main(); } catch (error) { console.error(`discipline check failed: ${error.message}`); process.exitCode = 1; }
}
