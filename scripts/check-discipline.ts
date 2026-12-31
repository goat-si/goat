#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { dirname, basename } from 'node:path';
import { pathToFileURL } from 'node:url';

import { readFileSync } from 'node:fs';
import { isAuthoredCodeFile, isAuthoredTestFile, inlineTestLines, checkDownwardOnlyCeilings, TEST_BLOAT_RATCHET_IDS } from './lib/ratchet-test-bloat.ts';
import { isWrapper, measureTsFunctions, testQuality } from './lib/discipline-ast.ts';
export { measureTsFunctions };

const SOURCE = /\.(?:[cm]?[jt]sx?|rs|go)$/i;
const AUTHORED_SOURCE = /\.(?:[cm]?[jt]sx?|rs|swift|kt|java|go)$/i;
const PROD_CODE = /\.(?:[cm]?[jt]sx?|rs|swift|kt|java|go|py|sh|css)$/i;
const TS_CODE = /\.[cm]?[jt]sx?$/i;
const HASH_COMMENT_FILE = /\.(?:sh|bash|py|ya?ml)$/i;
const COMMAND = /(?:^|\/)(?:scripts|\.github\/workflows|docs)(?:\/|$)|\.(?:sh|bash|ya?ml|md)$/i;
const COMMENT = /^(?:\/\/|#|\/\*)\s*discipline-allow:\s*([\w-]+)\s+(.+?)(?:\s*\*\/)?$/;
const EXEMPT_COMMENT = /^(?:\/\/|\/\*|\*)\s*(?:SAFETY:|SPDX-License-Identifier:|Copyright\b|Licensed under\b)/;
const HISTORY_SLOP = /\b(?:Wave\s*\d+|Batch\s*#?\d+|Beta\s*\d+|PR\s*#\d+|P[0-3]\s*#\d+)\b|^\s*\/\/\s*(?:fix(?:es|ed)?\s+)?#\d+\b|\b(?:for\s+now|temporary\s+workaround|workaround\s+for\s+(?:wave|batch|pr\s*#)|we\s+intentionally\s+(?:leave|keep|skip|bypass|workaround)|per\s+(?:wave|batch|lane|review\s+round\s*\d|R[12]\s+review))\b|^\s*\/\/\s*(?:Let me\b|I've added\b|I added\b|Here's the\b)/i;
const LANE_ID_SLOP = /\bLane\s+(?:[A-Z](?=$|[\s.,:;)])|[A-Z0-9_-]*\d[A-Za-z0-9_-]*)\b/;
const DIVIDER_OR_STEP = /^\s*\/\/\s*(?:[-=*]{4,}|(?:Arrange|Act|Assert|Given|When|Then|(?:Step|Phase)\s+\d+)\b[:\s-]*$)/i;
const OBVIOUS_NARRATION = /^\s*\/\/\s*(?:return(?:s|ing)?\s+(?:the\s+)?(?:result|value|null|undefined|true|false|early)|set(?:s|ting)?\s+(?:the\s+)?(?:state|value|flag)|increment(?:s|ing)?\s+(?:the\s+)?(?:counter|count|index)|check(?:s|ing)?\s+(?:if|whether)\s+\w+\s+(?:is|==|===)\s+(?:null|undefined|empty|none)|loop(?:s|ing)?\s+(?:over|through)\s+(?:the\s+)?\w+|import(?:s|ing)?\s+(?:the\s+)?\w+)\.?\s*$/i;
const COMMENTED_CODE = /^\s*\/\/\s*(?:(?:export\s+)?(?:const|let|var|function|class|interface|type|import|return|throw|await)\s+[^/\n]*[;{(}]|\w+\.[A-Za-z_]\w*\([^)\n]*\);)\s*$/;
const UNLINKED_TODO = /^\s*\/\/\s*(?:TODO|FIXME)\b(?![^\n]*(?:https?:\/\/|#\d+|\([a-z0-9_-]+\)))/i;
const TS_JSDOC_TYPE = /^\s*\*\s*@(?:param|returns?|type)\s+\{[^}]+\}/;
const STATIC_MARKUP_OR_CSS = /\brenderTo(?:StaticMarkup|String)\s*\(|\btoHave(?:Class|Style)\s*\(|(?:\bclassName\b|\bclassList\b|\bgetAttribute\s*\(\s*["'`]class["'`]\s*\))[^\n]*(?:\.(?:toContain|toMatch|toBe|toEqual|includes|contains)\s*\(|assert)|(?:expect|assert)[^\n]*(?:toContain|toMatch|includes)\s*\(\s*["'`][^"'`]*\b(?:class=|flex-(?:row|col|wrap|1)|grid-cols-\d|px-\d|py-\d|mx-\d|my-\d|gap-\d|rounded-(?:sm|md|lg|xl|full)|bg-(?:zinc|slate|gray|neutral|stone|red|blue|green|amber|white|black|transparent|background|card|muted|accent|primary|secondary)|text-(?:xs|sm|base|lg|xl|2xl|muted|foreground|primary)|border-(?:border|zinc|slate|gray|transparent)|font-(?:medium|semibold|bold)|tracking-|leading-|w-\[|h-\[|min-w-|max-w-|space-[xy]-|items-(?:center|start|end)|justify-(?:between|center|start|end))/;
const SELF_ASSERTION = /\bexpect\(\s*([A-Za-z_$][\w$]*|\d+|true|false|null|undefined)\s*\)\.(?:toBe|toEqual|toStrictEqual)\(\s*\1\s*\)|\bassert\.(?:equal|strictEqual|deepEqual)\(\s*([A-Za-z_$][\w$]*|\d+|true|false|null|undefined)\s*,\s*\2\s*\)|\bassert_eq!\(\s*([A-Za-z_]\w*|\d+|true|false)\s*,\s*\3\s*\)/;
const TEST_DECL = /^\s*(?:(?:test|it)(?:\.(?:concurrent|sequential|each|for))?\s*\(|#\[(?:[\w:]+::)?test\b|func\s+test[A-Z_]|@Test\b|func\s+Test[A-Z_])/;
const TEST_SUITE_NAME = /(?:[._-](?:test|tests|spec)\.[cm]?[jt]sx?|_tests?\.rs|_test\.go|Tests?\.swift|Tests?\.(?:kt|java))$/i;
const isNewTestSuite = (path, added) => TEST_SUITE_NAME.test(path) || added.some(a => TEST_DECL.test(a.text));
const REGEX_PRECEDING_WORD = /(?:^|[^\w$])(?:return|typeof|in|of|throw|case|yield|await|void|delete|new)$/;
const RUST_CHAR = /^(?:b)?'(?:\\(?:x[\da-fA-F]{2}|u\{[\da-fA-F_]+\}|.)|[^'\\\n])'/;

const RULES = {
  'test-fixed-sleep': ['Tests with a fake child and a short deadline', /\b(?:setTimeout|sleep|delay|Thread\.sleep|thread::sleep|tokio::time::sleep|time\.Sleep)\s*\(/, 'await a ready signal or use fake clocks instead of fixed sleeps'],
  'test-wall-clock': ['Tests with a fake child and a short deadline', /\b(?:(?:Date|performance)\.now\(\)|new Date\(\)|SystemTime::now\(\)|Instant::now\(\))/, 'inject a deterministic clock instead of asserting wall-clock time'],
  'test-unreasoned-skip': ['goat-discipline: truthful verification', /\b(?:test|it|describe)(?:\.\w+)*\.(?:skipIf|skip|only)\b|\bXCTSkip(?:If|Unless)?\b|@(?:Ignore|Disabled)\b|#\[ignore(?:\s*\]|\s*\()/, 'remove .only/.skip or provide an explicit ignore reason'],
  'test-static-markup-or-css-class': ['docs/operations/landing-speed.md §0.1', STATIC_MARKUP_OR_CSS, 'assert observable behavior, state, or ARIA/DOM semantics instead of static HTML or CSS classes'],
  'test-self-assertion': ['docs/operations/landing-speed.md §0.1', SELF_ASSERTION, 'assert against a fixed expected value from a real entry point, not a tautology'],
  'no-stub': ['Domain features and completion', /\b(?:todo!|unimplemented!)\s*\(\s*\)|\bthrow\s+(?:new\s+\w+\s*\()?\s*["'`]not implemented\b|\bTODO:\s*implement\b/i, 'implement the production path before committing'],
  'no-secret-dump': ['Never print process command lines or environments', /(?:^|[;&|]\s*)(?:\s*(?:sudo\s+)?(?:ps\s+(?:aux|-ef)\b|pgrep\s+-a\b|printenv\b|env\s*(?:$|[;&|])|cat\s+\/proc\/[^\s/]+\/(?:environ|cmdline)\b))/, 'inspect only non-secret fields (ps -o pid,etime,comm or named vars)'], // discipline-allow: no-secret-dump rule pattern definition
  'no-disk-rule-break': ['Worktrees, disk and caches', /(?:\bCARGO_INCREMENTAL\s*=\s*["']?1\b|\bincremental\s*=\s*true\b|\bRUSTC_WRAPPER\s*=|\bCARGO_TARGET_DIR\s*=|\bmktemp\s+-d\b.*\b(?:build|target)\b|--store-dir\b|\bnpm\s+install\b)/, 'use kache defaults, pnpm store, and fixed worktree build dirs'], // discipline-allow: no-disk-rule-break rule pattern definition
  'suppression-reason': ['GOAT quality ratchet: require-suppression-reason', /(?:eslint-disable(?:-next-line|-line)?|oxlint-disable(?:-next-line|-line)?|@ts-ignore|@ts-expect-error|#\[allow\(clippy::[^)]+\)\])/, 'fix the lint/type issue or append -- <reason>'],
};

export const RULE_IDS = [...Object.keys(RULES), 'comment-history-slop'];
const isBlockCommentLine = (t) => t === '*' || t.startsWith('* ') || t.startsWith('*\t') || t.startsWith('*/');
const isPureComment = (t) => t.startsWith('//') || t.startsWith('/*') || isBlockCommentLine(t);
const canStartRegex = (text, i) => {
  let j = i - 1;
  while (j >= 0 && (text[j] === ' ' || text[j] === '\t')) j--;
  return j < 0 || '=([,:!&|?{};\n'.includes(text[j]) || REGEX_PRECEDING_WORD.test(text.slice(Math.max(0, j - 16), j + 1));
};

export function extractLineComment(line, path = '') {
  const trimmed = line.trimStart(), hashLang = HASH_COMMENT_FILE.test(path), isRust = path.endsWith('.rs');
  if (trimmed.startsWith('//') || trimmed.startsWith('/*') || isBlockCommentLine(trimmed)) return trimmed;
  if (hashLang && trimmed.startsWith('#')) return trimmed;
  let quote = '', inRegex = false, inClass = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (inRegex) {
      if (ch === '\\') { i++; continue; }
      if (ch === '[') inClass = true; else if (ch === ']') inClass = false; else if (ch === '/' && !inClass) inRegex = false;
      continue;
    }
    if (quote) { if (ch === '\\') { i++; continue; } if (ch === quote) quote = ''; continue; }
    if (isRust && (ch === "'" || (ch === 'b' && line[i + 1] === "'"))) { const m = RUST_CHAR.exec(line.slice(i, i + 20)); if (m) i += m[0].length - 1; continue; }
    if (ch === '"' || ch === "'" || ch === '`') { quote = ch; continue; }
    if (ch === '/' && (line[i + 1] === '/' || line[i + 1] === '*') && line[i - 1] !== ':') return line.slice(i);
    if (hashLang && ch === '#' && (i === 0 || /\s/.test(line[i - 1]))) return line.slice(i);
    if (!isRust && !hashLang && ch === '/' && canStartRegex(line, i)) inRegex = true;
  }
  return '';
}

function allowed(path, text, id) {
  const match = extractLineComment(text, path).trim().match(COMMENT);
  return match?.[1] === id && match[2].trim().replace(/\s+/g, ' ').length >= 12;
}

function lowValueComment(path, line) {
  const comment = extractLineComment(line, path), isTs = /\.[cm]?tsx?$/i.test(path);
  return comment && !(path.endsWith('.rs') && /^\/\/(?:\/(?!\/)|!)/.test(comment)) && !EXEMPT_COMMENT.test(comment) && (HISTORY_SLOP.test(comment) || LANE_ID_SLOP.test(comment) || DIVIDER_OR_STEP.test(line) || OBVIOUS_NARRATION.test(line) || COMMENTED_CODE.test(line) || UNLINKED_TODO.test(line) || (isTs && TS_JSDOC_TYPE.test(line)));
}

export function inspectLine(path, line, previous = '', inline = false, useAst = false) {
  const authoredSource = isAuthoredCodeFile(path), source = SOURCE.test(path);
  if (AUTHORED_SOURCE.test(path) && !authoredSource) return [];
  const isTest = isAuthoredTestFile(path) || inline;
  const waived = id => allowed(path, line, id) || (isPureComment(previous.trim()) && allowed(path, previous, id));
  const out = [];
  for (const [id, [section, pattern, remedy]] of Object.entries(RULES)) {
    if (id.startsWith('test-') && (!isTest || (useAst && TS_CODE.test(path)))) continue;
    if (id === 'test-static-markup-or-css-class' && !TS_CODE.test(path)) continue;
    if (id === 'no-stub' && (!source || isTest)) continue;
    if ((id === 'no-secret-dump' || id === 'no-disk-rule-break') && !COMMAND.test(path)) continue;
    if (id === 'suppression-reason' && !source) continue;
    if (!pattern.test(line) || waived(id)) continue;
    if (id === 'test-wall-clock' && (!/assert|expect|assert_eq!|assert_ne!|require\.|t\.(?:Error|Fatal)/i.test(line) || /\b(?:clock|fakeClock|testClock)\b/i.test(line))) continue;
    if (id === 'test-unreasoned-skip' && /#\[ignore\s*=\s*"[^"\s][^"]*"\s*\]/.test(line)) continue;
    if (id === 'suppression-reason' && /(?:--|:)\s*\S.{2,}/.test(line.split(pattern)[1] || '')) continue;
    out.push({ id, section, remedy });
  }
  if (authoredSource && !waived('comment-history-slop')) {
    if (lowValueComment(path, line)) out.push({ id: 'comment-history-slop', section: 'docs/operations/landing-speed.md §0.1', remedy: 'delete low-value/history/step/TODO/JSDoc-type comment; keep only non-trivial why/SAFETY invariants' });
  }
  return out;
}

export function countEffectiveCodeLines(text) {
  let count = 0, inBlock = false;
  for (const raw of text.split('\n')) {
    let line = raw.trim();
    if (!line) continue;
    if (inBlock) { const end = line.indexOf('*/'); if (end < 0) continue; inBlock = false; line = line.slice(end + 2).trim(); if (!line) continue; }
    if (line.startsWith('//')) continue;
    if (line.startsWith('/*')) { const end = line.indexOf('*/', 2); if (end < 0) { inBlock = true; continue; } if (!line.slice(end + 2).trim()) continue; }
    count++;
  }
  return count;
}

function lineException(path, lines, line, id) {
  const previous = lines[line - 2] || '';
  return allowed(path, lines[line - 1] || '', id) || (isPureComment(previous.trim()) && allowed(path, previous, id));
}

function activeTestIssues(path, text) {
  const lines = text.split('\n');
  return testQuality(text, path).filter(f => !lineException(path, lines, f.line, f.id));
}

function checkFile(path, before, after, fresh, report) {
  const test = isAuthoredTestFile(path), js = TS_CODE.test(path);
  const cap = test ? (path.endsWith('.rs') ? 1000 : 800) :
    js ? (path.endsWith('.mjs') ? 600 : 500) : path.endsWith('.rs') ? 1000 : Infinity;
  const lines = countEffectiveCodeLines(after), previous = countEffectiveCodeLines(before);
  if (lines > Math.max(cap, previous)) report('orca-per-path-no-growth', 1, `${lines} effective lines (cap ${cap}, base ${previous})`);
  if (!js) return;
  if (test) {
    const inventory = new Map();
    for (const {id} of activeTestIssues(path, before)) inventory.set(id, (inventory.get(id) ?? 0) + 1);
    for (const {id, line, detail} of activeTestIssues(path, after)) {
      if (inventory.get(id)) inventory.set(id, inventory.get(id) - 1);
      else report(id, line, detail);
    }
    return;
  }
  if (!/^index\./.test(basename(path)) && isWrapper(after, path) && (fresh || !isWrapper(before, path))) {
    report('no-wrapper-reexport', 1, 'import directly from the owning module');
  }
  const previousFns = measureTsFunctions(before, path);
  for (const [name, fn] of measureTsFunctions(after, path)) {
    const old = previousFns.get(name);
    if (fn.lines > Math.max(200, old?.lines ?? 0) || fn.branches > Math.max(40, old?.branches ?? 0)) {
      report('orca-function-budget', fn.line, `${name} has ${fn.lines} lines and ${fn.branches} branches`);
    }
  }
}

function checkComments(path, added, report) {
  let comments = 0, total = 0, run = 0, last = 0;
  for (const {text, line} of added) {
    const trimmed = text.trim();
    if (!trimmed) continue;
    total++;
    const comment = extractLineComment(text, path);
    if (!comment || (path.endsWith('.rs') && /^\/\/(?:\/(?!\/)|!)/.test(comment))) { run = 0; continue; }
    if (['/**', '/*', '*/'].includes(trimmed)) continue;
    comments++;
    if (!isPureComment(trimmed)) { run = 0; continue; }
    run = line <= last + 2 ? run + 1 : 1;
    if (run === 5) report('comment-block-over-4-lines', line, 'keep ordinary comment blocks to four lines');
    last = line;
  }
  if (comments > 30 && comments * 4 > total) report('comment-bloat-ratio', 1, `${comments} of ${total} added lines include comments`);
}

const stem = path => basename(path).replace(/\.[^.]+$/, '').replace(/(?:[._-](?:test|tests|spec)|Tests?)$/i, '').toLowerCase();
const owner = path => dirname(path) + '/' + stem(path);
function checkSibling(file, files, baseDirFiles, report) {
  const dir = dirname(file.path), name = stem(file.path);
  const fresh = files.filter(f => f.status === 'A' && dirname(f.path) === dir && f.path !== file.path);
  const others = [...baseDirFiles(dir).map(n => dir + '/' + n), ...fresh.map(f => f.path)].filter(isAuthoredTestFile);
  const matching = others.find(p => stem(p) === name || (stem(p).length >= 3 && name.startsWith(stem(p))));
  const paired = fresh.some(f => isAuthoredCodeFile(f.path) && !isAuthoredTestFile(f.path) && stem(f.path) === name);
  if (matching || (!paired && others.length && file.added > 80)) {
    report('test-no-duplicate-sibling-file', 1, 'extend ' + (matching || others[0]));
  }
}

function validTrain(entries) {
  return Array.isArray(entries) && entries.length > 0 &&
    entries.every(e => Number.isSafeInteger(e?.pr) && e.pr > 0 && typeof e.sha === 'string' && /^[0-9a-f]{40}$/.test(e.sha)) &&
    new Set(entries.map(e => e.pr)).size === entries.length && new Set(entries.map(e => e.sha)).size === entries.length;
}

function checkLimits(before, after) {
  const base = JSON.parse(before), next = JSON.parse(after);
  if (!base?.ratchets || !next?.ratchets) throw Error('missing ratchets');
  if (TEST_BLOAT_RATCHET_IDS.every(id => !Object.hasOwn(base.ratchets, id)) && base.baselineCommit) {
    if (!Object.keys(base.ratchets).length) throw Error('empty base ratchets');
    for (const id of TEST_BLOAT_RATCHET_IDS) base.ratchets[id] = next.ratchets[id];
  }
  return checkDownwardOnlyCeilings(base, next);
}

function inspectNewLines(path, added, lines, inline, findings) {
  for (const a of added) {
    for (const issue of inspectLine(path, a.text, lines[a.line - 2] || '', inline.has(a.line), true)) {
      findings.push({path, line: a.line, id: issue.id, detail: issue.remedy});
    }
  }
}

function reporter(path, lines, findings) {
  return (id, line, detail) => {
    const local = lineException(path, lines, line, id);
    if (!local || ['ratchet-ceiling-raised', 'orca-per-path-no-growth', 'orca-function-budget'].includes(id)) {
      findings.push({path, line, id, detail});
    }
  };
}

const relevant = (path, old) => PROD_CODE.test(path) || COMMAND.test(path) || old === 'scripts/ratchets.json';

export function inspectDiffBudget({ files, addedLines, deletedLines = [], baseDirFiles = () => [],
    readBaseFile = () => '', readHeadFile = () => '', inspectAdded = false, verifiedTrain = false }) {
  const findings = [], notes = [];
  const additions = Map.groupBy(addedLines, a => a.path), deletions = Map.groupBy(deletedLines, d => d.path);
  const areas = new Map();
  let netProd = 0, netTest = 0, netDecls = 0, newTests = 0;
  for (const f of files) {
    const {path} = f, old = f.oldPath || path;
    const fresh = f.status === 'A', removed = f.status === 'D';
    const added = additions.get(path) ?? [], deleted = deletions.get(old) ?? [];
    const authored = isAuthoredCodeFile(path);
    if (AUTHORED_SOURCE.test(path) && !authored) continue;
    if (!relevant(path, old)) continue;
    const before = fresh ? '' : readBaseFile(old), after = removed ? '' : readHeadFile(path);
    const lines = after.split('\n');
    const ratioWaived = added.some(a => a.line <= 3 && allowed(path, a.text, 'test-bloat-ratio'));
    const report = reporter(path, lines, findings);
    if ([path, old].includes('scripts/ratchets.json')) {
      if (path !== old || removed) throw Error('cannot remove or rename ratchets.json');
      const errors = checkLimits(before, after);
      if (errors.length) report('ratchet-ceiling-raised', 1, errors.join(', '));
    }
    const test = isAuthoredTestFile(path), wasTest = isAuthoredTestFile(old);
    const inline = inlineTestLines(path, after), wasInline = inlineTestLines(old, before);
    if (inspectAdded) inspectNewLines(path, added, lines, inline, findings);
    if (authored && !removed) {
      checkFile(path, test === wasTest ? before : '', after, fresh, report);
      checkComments(path, added, report);
      if (fresh && test && isNewTestSuite(path, added)) {
        newTests++;
        checkSibling(f, files, baseDirFiles, report);
      }
    }
    if (!PROD_CODE.test(path)) continue;
    const tests = test ? f.added : added.filter(a => inline.has(a.line)).length;
    const lost = wasTest ? f.deleted : deleted.filter(d => wasInline.has(d.line)).length;
    const prod = f.added - tests;
    netProd += prod - (f.deleted - lost);
    netTest += tests - lost;
    netDecls += added.filter(a => (test || inline.has(a.line)) && TEST_DECL.test(a.text)).length
      - deleted.filter(d => (wasTest || wasInline.has(d.line)) && TEST_DECL.test(d.text)).length;
    const key = owner(path);
    const area = areas.get(key) ?? { path, test: 0, prod: 0 };
    if (tests > lost && !ratioWaived) { area.test += tests; area.path = path; }
    area.prod += prod;
    areas.set(key, area);
  }
  const excess = [...areas.values()].filter(a => a.test > a.prod);
  // Each member of a verified train already passed this sum against its own base.
  if (!verifiedTrain && netTest > 0 && excess.reduce((n, a) => n + a.test, 0) > 100) {
    for (const a of excess) findings.push({path: a.path, line: 1, id: 'test-bloat-ratio', detail: `added ${a.test} test vs ${a.prod} related production lines`});
  }
  if (netProd > 500) notes.push({id: 'pr-oversized-diff', detail: `net +${netProd} production lines. Consider a split by responsibility above 500 lines. This does not fail the check`});
  if (netDecls >= 8 || netTest >= 150 || newTests) notes.push({id: 't3-test-growth', detail: `net ${netDecls} test declarations, ${netTest} test lines, ${newTests} new test files`});
  return {findings, notes};
}

export function addedLines(range, cwd = process.cwd()) {
  const diff = execFileSync('git', ['-c', 'core.quotepath=false', '-c', 'diff.renameLimit=0', 'diff', '--find-renames', '--no-ext-diff', '-U3', ...range, '--'], { cwd, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024, windowsHide: true });
  return parseDiff(diff);
}

export function parseDiff(diff, removed = false) {
  const result = [], marker = removed ? '-' : '+', header = removed ? '--- a/' : '+++ b/';
  let path = '', number = 0;
  for (const line of diff.split('\n')) {
    if (line.startsWith('diff --git ')) number = 0;
    else if (!number && line.startsWith(header)) path = line.slice(6).replace(/\t$/, '');
    else if (line.startsWith('@@ ')) {
      const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line);
      number = Number(m[removed ? 1 : 2]);
    } else if (number && line.startsWith(marker)) result.push({ path, line: number++, text: line.slice(1) });
    else if (line.startsWith(' ') && number) number++;
  }
  return result;
}

function diffFileStats(range, cwd = process.cwd()) {
  const runDiff = (flag) => execFileSync('git', ['-c', 'core.quotepath=false', '-c', 'diff.renameLimit=0', 'diff', '--find-renames', flag, '-z', ...range, '--'], { cwd, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024, windowsHide: true }).split('\0');
  const statuses = new Map(), oldPaths = new Map(), st = runDiff('--name-status');
  for (let i = 0; i < st.length; i++) {
    const code = st[i]; if (!code) continue;
    if (code.startsWith('R') || code.startsWith('C')) { statuses.set(st[i + 2] || '', code[0]); oldPaths.set(st[i + 2] || '', st[i + 1] || ''); i += 2; }
    else { statuses.set(st[i + 1] || '', code[0]); i += 1; }
  }
  const files = [], nt = runDiff('--numstat');
  for (let i = 0; i < nt.length; i++) {
    const rec = nt[i]; if (!rec) continue;
    const parts = rec.split('\t'); let path = parts[2] || '';
    if (!path) { path = nt[i + 2] || ''; i += 2; }
    if (isAuthoredCodeFile(path) && parts[0] === '-') throw Error('binary source diff: ' + path);
    files.push({ status: statuses.get(path) || 'M', oldPath: oldPaths.get(path) || path, path, added: parts[0] === '-' ? 0 : Number(parts[0]) || 0, deleted: parts[1] === '-' ? 0 : Number(parts[1]) || 0 });
  }
  return files;
}

function git(...args) {
  return execFileSync('git', args, {encoding: 'utf8', maxBuffer: 256 * 1024 * 1024, windowsHide: true});
}

function verifyTrain(base, head) {
  if (process.env.DISCIPLINE_TRAIN !== '1') return false;
  const entries = JSON.parse(readFileSync(process.env.DISCIPLINE_MANIFEST, 'utf8'));
  if (!validTrain(entries)) throw Error('invalid verified train manifest');
  let tip = base;
  for (const {sha} of entries) {
    const tree = git('merge-tree', '--write-tree', tip, sha).trim();
    tip = git('-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid',
      'commit-tree', tree, '-p', tip, '-p', sha, '-m', 'Verify train tree').trim();
  }
  if (git('rev-parse', tip + '^{tree}') !== git('rev-parse', head + '^{tree}')) throw Error('train tree differs from manifest');
  return true;
}

function main() {
  const [arg, head = 'HEAD'] = process.argv.slice(2);
  const base = arg || process.env.DISCIPLINE_BASE ||
    (process.env.GITHUB_EVENT_NAME === 'pull_request' ? 'HEAD^1' : git('merge-base', 'origin/goat2', head).trim());
  const range = [base, head];
  const verifiedTrain = verifyTrain(base, head);
  const raw = git('-c', 'core.quotepath=false', '-c', 'diff.renameLimit=0', 'diff', '--find-renames', '--no-ext-diff', '--no-textconv', '-U3', ...range, '--');
  const directories = new Map();
  for (const path of git('ls-tree', '-rz', '--name-only', base).split('\0').filter(isAuthoredTestFile)) {
    const dir = dirname(path);
    if (!directories.has(dir)) directories.set(dir, []);
    directories.get(dir).push(basename(path));
  }
  const files = diffFileStats(range);
  const added = parseDiff(raw);
  const counts = Map.groupBy(added, a => a.path);
  for (const f of files) {
    if (isAuthoredCodeFile(f.path) && (counts.get(f.path)?.length ?? 0) !== f.added) throw Error('incomplete diff for ' + f.path);
  }
  const budget = inspectDiffBudget({
    files, addedLines: added, deletedLines: parseDiff(raw, true), inspectAdded: true, verifiedTrain,
    baseDirFiles: dir => directories.get(dir) ?? [],
    readBaseFile: path => git('show', base + ':' + path),
    readHeadFile: path => git('show', head + ':' + path),
  });
  for (const note of budget.notes) console.log(`discipline: note [${note.id}]: ${note.detail}`);
  for (const f of budget.findings) console.error(`${f.path}:${f.line}: ${f.id}: ${f.detail}`);
  console.log(`discipline: ${budget.findings.length} finding(s)`);
  if (budget.findings.length) process.exitCode = 1;
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try { main(); } catch (error) { console.error(`discipline check failed: ${error.message}`); process.exitCode = 1; }
}
