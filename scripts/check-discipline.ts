#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { dirname, basename } from 'node:path';
import { pathToFileURL } from 'node:url';

const TEST = /(?:^|\/)(?:tests?|__tests__|e2e|[^/]+_tests)(?:\/|$)|(?:[._-](?:test|tests|spec)\.[^/]+$)|(?:(?:^|\/)tests(?:_[^/]+)?\.rs$)|(?:_tests?(?:_[^/]+)?\.rs$)|(?:Tests?\.(?:swift|kt|java)$)|(?:(?:^|\/)src\/(?:test|androidTest)[^/]*\/)|(?:_test\.go$)/i;
const SOURCE = /\.(?:[cm]?[jt]sx?|rs|go)$/i;
const AUTHORED_SOURCE = /\.(?:[cm]?[jt]sx?|rs|swift|kt|java|go)$/i;
const PROD_CODE = /\.(?:[cm]?[jt]sx?|rs|swift|kt|java|go|py|sh|css)$/i;
const TS_CODE = /\.[cm]?[jt]sx?$/i;
const HASH_COMMENT_FILE = /\.(?:sh|bash|py|ya?ml)$/i;
const GENERATED = /(?:^|\/)(?:_?generated|__snapshots__|fixtures?|dist|dist-electron|node_modules|build|coverage|target|vendor)\/|\.(?:gen|generated|graphql)\.[cm]?[jt]sx?$|\.generated\.(?:rs|swift|kt|java)$|\.d\.[cm]?ts$/i;
const COMMAND = /(?:^|\/)(?:scripts|\.github\/workflows|docs)(?:\/|$)|\.(?:sh|bash|ya?ml|md)$/i;
const COMMENT = /(?:\/\/|#|\/\*|\*)\s*discipline-allow:\s*([\w-]+)\s+(\S.*)/;
const TEST_BUDGET_OK = /(?:\/\/|#|\/\*|\*)\s*(?:test-budget-ok:|discipline-allow:\s*(?:test-bloat-ratio|test-no-duplicate-sibling-file))\s+\S/;
const PR_SIZE_OK = /(?:\/\/|#|\/\*|\*)\s*(?:pr-size-ok:|discipline-allow:\s*pr-oversized-diff)\s+\S/;
const COMMENT_BUDGET_OK = /(?:\/\/|#|\/\*|\*)\s*(?:comment-budget-ok:|discipline-allow:\s*(?:comment-bloat-ratio|comment-block-over-4-lines))\s+\S/;
const FILE_SIZE_OK = /(?:\/\/|#|\/\*|\*)\s*(?:file-size-ok:|discipline-allow:\s*(?:orca-per-path-no-growth|orca-function-budget|no-wrapper-reexport))\s+\S/;
const EXEMPT_COMMENT = /\b(?:SAFETY:|regex-linear-ok:|SPDX-License-Identifier|Copyright\b|Licensed under|eslint-disable|oxlint-disable|@ts-(?:expect-error|ignore|nocheck)|ratchet-allow|discipline-allow:|test-budget-ok:|pr-size-ok:|comment-budget-ok:|file-size-ok:)|#\[allow\(/; // discipline-allow: suppression-reason rule pattern definition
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
const SYNTHETIC_PR_MERGE = /^Merge [0-9a-f]{40} into [0-9a-f]{40}$/;
const BRANCH_TOKENS = /\b(?:if|for|while|case|catch)\b|&&|\|\||\?\?|\?(?![.:])/g;
const REGEX_PRECEDING_WORD = /(?:^|[^\w$])(?:return|typeof|in|of|throw|case|yield|await|void|delete|new)$/;
const RUST_CHAR = /^(?:b)?'(?:\\.|[^'\\\n])'/;
const DOWNWARD_RATCHETS = ['test-files-total', 'test-lines-total', 'test-files-over-1000', 'comment-lines-total'];

const RULES = {
  'test-fixed-sleep': ['Tests with a fake child and a short deadline', /\b(?:setTimeout|sleep|thread::sleep|tokio::time::sleep|time\.Sleep)\s*\(/, 'await a ready signal or use fake clocks instead of fixed sleeps'],
  'test-wall-clock': ['Tests with a fake child and a short deadline', /\b(?:Date\.now\(\)|new Date\(\)|SystemTime::now\(\)|Instant::now\(\))/, 'inject a deterministic clock instead of asserting wall-clock time'],
  'test-unreasoned-skip': ['goat-discipline: truthful verification', /\b(?:test|it|describe)\.(?:skip|only)\s*\(|#\[ignore(?:\s*\]|\s*\()/, 'remove .only/.skip or provide an explicit ignore reason'],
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
    if (isRust && (ch === "'" || (ch === 'b' && line[i + 1] === "'"))) { const m = RUST_CHAR.exec(line.slice(i, i + 8)); if (m) i += m[0].length - 1; continue; }
    if (ch === '"' || ch === "'" || ch === '`') { quote = ch; continue; }
    if (ch === '/' && (line[i + 1] === '/' || line[i + 1] === '*') && line[i - 1] !== ':') return line.slice(i);
    if (hashLang && ch === '#' && (i === 0 || /\s/.test(line[i - 1]))) return line.slice(i);
    if (!isRust && !hashLang && ch === '/' && canStartRegex(line, i)) inRegex = true;
  }
  return '';
}

export function inspectLine(path, line, previous = '') {
  if (GENERATED.test(path)) return [];
  const isTest = TEST.test(path), source = SOURCE.test(path), authoredSource = AUTHORED_SOURCE.test(path);
  const allow = [extractLineComment(line, path), extractLineComment(previous, path)].map(s => s.match(COMMENT)).filter(Boolean);
  const out = [];
  for (const [id, [section, pattern, remedy]] of Object.entries(RULES)) {
    if (id.startsWith('test-') && !isTest) continue;
    if (id === 'no-stub' && (!source || isTest)) continue;
    if ((id === 'no-secret-dump' || id === 'no-disk-rule-break') && !COMMAND.test(path)) continue;
    if (id === 'suppression-reason' && !source) continue;
    if (!pattern.test(line) || allow.some(m => m[1] === id)) continue;
    if (id === 'test-wall-clock' && (!/assert|expect|assert_eq!|assert_ne!|require\.|t\.(?:Error|Fatal)/i.test(line) || /\b(?:clock|fakeClock|testClock)\b/i.test(line))) continue;
    if (id === 'test-unreasoned-skip' && /#\[ignore\s*=\s*"[^"\s][^"]*"\s*\]/.test(line)) continue;
    if (id === 'suppression-reason' && /(?:--|:)\s*\S.{2,}/.test(line.split(pattern)[1] || '')) continue;
    out.push({ id, section, remedy });
  }
  if (authoredSource && !allow.some(m => m[1] === 'comment-history-slop')) {
    const comment = extractLineComment(line, path), isTs = /\.[cm]?tsx?$/i.test(path);
    const lowValue = comment && !EXEMPT_COMMENT.test(comment) && (HISTORY_SLOP.test(comment) || LANE_ID_SLOP.test(comment) || DIVIDER_OR_STEP.test(line) || OBVIOUS_NARRATION.test(line) || COMMENTED_CODE.test(line) || UNLINKED_TODO.test(line) || (isTs && TS_JSDOC_TYPE.test(line)));
    if (lowValue) out.push({ id: 'comment-history-slop', section: 'docs/operations/landing-speed.md §0.1', remedy: 'delete low-value/history/step/TODO/JSDoc-type comment; keep only non-trivial why/SAFETY invariants' });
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

function maskJsText(text) {
  const out = text.split('');
  const blank = (a, b) => { for (let k = a; k < b && k < text.length; k++) if (text[k] !== '\n') out[k] = ' '; };
  for (let i = 0; i < text.length; ) {
    const ch = text[i];
    if (ch === '/' && text[i + 1] === '/') { const nl = text.indexOf('\n', i + 2); const e = nl < 0 ? text.length : nl; blank(i, e); i = e; continue; }
    if (ch === '/' && text[i + 1] === '*') { const c = text.indexOf('*/', i + 2); const e = c < 0 ? text.length : c + 2; blank(i, e); i = e; continue; }
    if (ch === '"' || ch === "'" || ch === '`') {
      const q = ch, s = i++;
      while (i < text.length) { if (text[i] === '\\') { i += 2; continue; } if (text[i] === '\n' && q !== '`') break; if (text[i] === q) { i++; break; } i++; }
      blank(s, i); continue;
    }
    if (ch === '/' && canStartRegex(text, i)) {
      let k = i + 1, cls = false, end = -1;
      for (; k < text.length && text[k] !== '\n'; k++) {
        if (text[k] === '\\') { k++; continue; }
        if (text[k] === '[') cls = true; else if (text[k] === ']') cls = false; else if (text[k] === '/' && !cls) { end = k + 1; break; }
      }
      if (end > 0) { blank(i, end); i = end; continue; }
    }
    i++;
  }
  return out.join('');
}

function findFnBodyStart(masked, parenOpen) {
  let p = 0, i = parenOpen;
  for (; i < masked.length; i++) { if (masked[i] === '(') p++; else if (masked[i] === ')' && --p === 0) { i++; break; } }
  if (p !== 0) return -1;
  while (i < masked.length && /\s/.test(masked[i])) i++;
  if (masked[i] === '{') return i;
  if (masked[i] !== ':') return -1;
  let ang = 0, brc = 0, prn = 0, brk = 0;
  for (i++; i < masked.length; i++) {
    const c = masked[i];
    if (c === '<') ang++; else if (c === '>' && ang > 0) ang--;
    else if (c === '(') prn++; else if (c === ')' && prn > 0) prn--;
    else if (c === '[') brk++; else if (c === ']' && brk > 0) brk--;
    else if (c === '{') {
      if (ang === 0 && prn === 0 && brk === 0 && brc === 0) {
        let j = i - 1; while (j >= 0 && /\s/.test(masked[j])) j--;
        if (!':|&(=?,'.includes(masked[j] || '')) return i;
      }
      brc++;
    } else if (c === '}' && brc > 0) brc--;
    else if (c === ';' && ang === 0 && prn === 0 && brk === 0 && brc === 0) return -1;
  }
  return -1;
}

export function measureTsFunctions(text) {
  const masked = maskJsText(text), map = new Map();
  const headRe = /(?:^|\n)[ \t]*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s+([A-Za-z_$][\w$]*)\s*(?:<[^>\n]*>\s*)?\(/g;
  for (const m of masked.matchAll(headRe)) {
    const startIdx = m.index + (m[0].startsWith('\n') ? 1 : 0);
    const bodyStart = findFnBodyStart(masked, m.index + m[0].length - 1);
    if (bodyStart < 0) continue;
    let depth = 0, end = bodyStart;
    for (; end < masked.length; end++) { if (masked[end] === '{') depth++; else if (masked[end] === '}' && --depth === 0) { end++; break; } }
    if (depth !== 0) continue;
    const slice = masked.slice(startIdx, end);
    map.set(m[1], { line: masked.slice(0, startIdx).split('\n').length, lines: slice.split('\n').filter(l => l.trim()).length, branches: (slice.match(BRANCH_TOKENS) || []).length });
  }
  return map;
}

const perPathCap = (p) => GENERATED.test(p) ? null : TS_CODE.test(p) ? (TEST.test(p) ? 800 : p.endsWith('.mjs') ? 600 : 500) : (/^crates\/.*\.rs$/i.test(p) && !TEST.test(p) ? 1000 : null);
const testStem = (p) => basename(p).replace(/\.(?:test|spec)\.[cm]?[jt]sx?$/i, '').replace(/(?:_tests?(?:_[^/.]+)?|\.test)\.rs$/i, '').replace(/Tests?\.(?:swift|kt|java)$/i, '').replace(/_test\.go$/i, '').replace(/\.[^.]+$/, '').toLowerCase();
const packageRoot = (p) => (/^(?:apps|packages|crates|tools)\/[^/]+|^native\/[^/]+|^scripts/.exec(p)?.[0]) || dirname(p);

function checkMonotonicRatchets(files, readBaseFile, readHeadFile, findings) {
  if (!files.some(f => f.path === 'scripts/ratchets.json')) return;
  try {
    const baseText = readBaseFile('scripts/ratchets.json'), headText = readHeadFile('scripts/ratchets.json');
    if (!baseText || !headText) return;
    const baseR = JSON.parse(baseText).ratchets || {}, headR = JSON.parse(headText).ratchets || {};
    for (const id of DOWNWARD_RATCHETS) {
      const b = baseR[id]?.max, h = headR[id]?.max;
      if (typeof b === 'number' && typeof h === 'number' && h > b) findings.push({ path: 'scripts/ratchets.json', line: 1, id: 'ratchet-ceiling-raised', detail: `downward-only ceiling ${id} raised (${h} > base ${b}); prune bloat instead` });
    }
  } catch { /* invalid JSON handled by check:ratchets */ }
}

function checkOrcaBudgets(files, addedByFile, readBaseFile, readHeadFile, findings) {
  for (const f of files) {
    const cap = f.status === 'D' ? null : perPathCap(f.path);
    const headText = cap === null ? null : readHeadFile(f.path);
    if (headText == null || (addedByFile.get(f.path) || []).some(t => FILE_SIZE_OK.test(extractLineComment(t, f.path)))) continue;
    const baseText = f.status === 'A' ? '' : (readBaseFile(f.oldPath || f.path) ?? '');
    const headCode = countEffectiveCodeLines(headText), baseCode = baseText ? countEffectiveCodeLines(baseText) : 0;
    if (headCode > cap && headCode > baseCode) findings.push({ path: f.path, line: 1, id: 'orca-per-path-no-growth', detail: `${headCode} effective code lines (cap ${cap}, base ${baseCode}); keep over-cap files non-growing or split (allow: // file-size-ok: <reason>)` });
    if (TS_CODE.test(f.path) && !TEST.test(f.path)) {
      if (f.status === 'A' && headCode > 0 && headCode <= 3 && !/\/index\.[cm]?[jt]sx?$/.test(f.path) && /^export\s+(?:type\s+)?(?:\*|\{[^}]+\})\s+from\s*;?\s*$/.test(maskJsText(headText).trim())) {
        findings.push({ path: f.path, line: 1, id: 'no-wrapper-reexport', detail: 'new single re-export wrapper file; import from the owning module directly (allow: // file-size-ok: <reason>)' });
      }
      const baseFns = baseText ? measureTsFunctions(baseText) : new Map();
      for (const [name, cur] of measureTsFunctions(headText)) {
        const prev = baseFns.get(name), maxL = prev && prev.lines > 200 ? prev.lines + 25 : 200, maxB = prev && prev.branches > 40 ? prev.branches + 5 : 40;
        if (cur.lines > maxL || cur.branches > maxB) findings.push({ path: f.path, line: cur.line, id: 'orca-function-budget', detail: `fn ${name}: ${cur.lines}L/${cur.branches} branches (cap ${maxL}L/${maxB} branches); split helper (allow: // file-size-ok: <reason>)` });
      }
    }
  }
}

function checkCommentBudgets(added, findings) {
  if (added.some(a => COMMENT_BUDGET_OK.test(extractLineComment(a.text, a.path)))) return;
  let commentAdd = 0, codeAdd = 0, run = 0, runStart = 0, runPath = '', lastLine = -1;
  const flushRun = () => { if (run > 4) findings.push({ path: runPath, line: runStart, id: 'comment-block-over-4-lines', detail: `${run}-line comment block (max 4 lines); keep code self-evident or allow: // comment-budget-ok: <reason>` }); run = 0; };
  for (const item of added) {
    if (GENERATED.test(item.path) || !AUTHORED_SOURCE.test(item.path)) { flushRun(); continue; }
    const trimmed = item.text.trim();
    if (!trimmed) { flushRun(); continue; }
    if (isPureComment(trimmed)) {
      if (trimmed === '/**' || trimmed === '/*' || trimmed === '*/') { lastLine = item.line; continue; }
      if (!EXEMPT_COMMENT.test(trimmed)) {
        commentAdd++;
        if (item.path === runPath && item.line === lastLine + 1) run++; else { flushRun(); run = 1; runPath = item.path; runStart = item.line; }
        lastLine = item.line;
      } else flushRun();
    } else { flushRun(); codeAdd++; }
  }
  flushRun();
  const total = commentAdd + codeAdd;
  if (commentAdd > 30 && total > 0 && commentAdd / total > 0.25) findings.push({ path: '(diff)', line: 1, id: 'comment-bloat-ratio', detail: `added ${commentAdd} comment lines (${Math.round((commentAdd / total) * 100)}% of ${total} source lines, cap: 25% when >30); allow: // comment-budget-ok: <reason>` });
}

function checkSiblingTestFiles(files, addedByFile, baseDirFiles, newProdStems, findings) {
  for (const f of files) {
    if (f.status !== 'A' || GENERATED.test(f.path) || !TEST.test(f.path) || !AUTHORED_SOURCE.test(f.path)) continue;
    if ((addedByFile.get(f.path) || []).some(t => TEST_BUDGET_OK.test(extractLineComment(t, f.path)))) continue;
    const dir = dirname(f.path);
    const siblings = (baseDirFiles(dir) || []).filter(n => { const p = dir === '.' ? n : `${dir}/${n}`; return p !== f.path && !GENERATED.test(p) && TEST.test(p) && AUTHORED_SOURCE.test(p); });
    if (siblings.length === 0) continue;
    const stem = testStem(f.path), hasNewProd = newProdStems.has(`${dir}::${stem}`) || newProdStems.has(`${packageRoot(f.path)}::${stem}`);
    const sharesPrefix = siblings.some(s => { const st = testStem(s); return st.length >= 3 && stem !== st && stem.startsWith(st); });
    if (!hasNewProd && (sharesPrefix || f.added > 80)) findings.push({ path: f.path, line: 1, id: 'test-no-duplicate-sibling-file', detail: `new test file (+${f.added}L) alongside ${siblings[0]}; consolidate or allow: // test-budget-ok: <reason>` });
  }
}

export function inspectDiffBudget({ files, addedLines: added, deletedLines = [], baseDirFiles = () => [], readBaseFile = () => null, readHeadFile = () => null, subjects = [], isTrainOrMerge = false }) {
  const findings = [], notes = [];
  checkMonotonicRatchets(files, readBaseFile, readHeadFile, findings);
  if (isTrainOrMerge) return { findings, notes };
  const addedByFile = new Map(), newProdStems = new Set(), newTestFiles = [];
  for (const item of added) { const list = addedByFile.get(item.path) || []; list.push(item.text); addedByFile.set(item.path, list); }
  let testAdd = 0, testDel = 0, prodAdd = 0, prodDel = 0;
  for (const f of files) {
    if (GENERATED.test(f.path)) continue;
    const isTest = TEST.test(f.path);
    if (isTest && AUTHORED_SOURCE.test(f.path)) { testAdd += f.added; testDel += f.deleted; if (f.status === 'A') newTestFiles.push(f.path); }
    else if (!isTest && PROD_CODE.test(f.path)) {
      prodAdd += f.added; prodDel += f.deleted;
      if (f.status === 'A') { const stem = testStem(f.path); newProdStems.add(`${dirname(f.path)}::${stem}`); newProdStems.add(`${packageRoot(f.path)}::${stem}`); }
    }
  }
  checkOrcaBudgets(files, addedByFile, readBaseFile, readHeadFile, findings);
  checkSiblingTestFiles(files, addedByFile, baseDirFiles, newProdStems, findings);
  if (testAdd > 100 && testAdd > testDel && testAdd > prodAdd && !added.some(a => TEST.test(a.path) && TEST_BUDGET_OK.test(extractLineComment(a.text, a.path)))) {
    findings.push({ path: '(diff)', line: 1, id: 'test-bloat-ratio', detail: `added ${testAdd} test lines (-${testDel}) vs ${prodAdd} prod lines (cap: test_add <= prod_add when >100 added test lines and net positive); allow: // test-budget-ok: <reason>` });
  }
  const netProd = prodAdd - prodDel;
  if (netProd > 500 && !subjects.some(s => /^(?:refactor|debloat)(?:\([^)]*\))?:/i.test(s)) && !added.some(a => PR_SIZE_OK.test(extractLineComment(a.text, a.path)))) {
    findings.push({ path: '(diff)', line: 1, id: 'pr-oversized-diff', detail: `net +${netProd} prod lines (+${prodAdd}/-${prodDel}, atomic cap: 500); split PR, use refactor: scope, or allow: // pr-size-ok: <reason>` });
  }
  checkCommentBudgets(added, findings);
  const netDecls = added.filter(a => !GENERATED.test(a.path) && TEST.test(a.path) && TEST_DECL.test(a.text)).length - deletedLines.filter(d => !GENERATED.test(d.path) && TEST.test(d.path) && TEST_DECL.test(d.text)).length;
  const netTest = testAdd - testDel;
  if (netDecls >= 8 || netTest >= 150 || newTestFiles.length > 0) notes.push({ id: 't3-test-growth', detail: `net ${netDecls >= 0 ? '+' : ''}${netDecls} test decls, ${netTest >= 0 ? '+' : ''}${netTest} test lines, ${newTestFiles.length} new test file(s); review keep bar (proof vs permanent test)` });
  return { findings, notes };
}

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

function parseDeletedDiff(diff) {
  const result = []; let path = '';
  for (const line of diff.split('\n')) {
    if (line.startsWith('--- a/')) path = line.slice(6);
    else if (line.startsWith('-') && !line.startsWith('---')) result.push({ path, text: line.slice(1) });
  }
  return result;
}

function diffFileStats(range, cwd = process.cwd()) {
  const runDiff = (flag) => execFileSync('git', ['-c', 'core.quotepath=false', '-c', 'diff.renameLimit=0', 'diff', '--find-renames', flag, '-z', ...range, '--'], { cwd, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, windowsHide: true }).split('\0');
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
    files.push({ status: statuses.get(path) || 'M', oldPath: oldPaths.get(path) || path, path, added: parts[0] === '-' ? 0 : Number(parts[0]) || 0, deleted: parts[1] === '-' ? 0 : Number(parts[1]) || 0 });
  }
  return files;
}

function diffContext(base, head, useMergeBase, cwd = process.cwd()) {
  const git = (...args) => execFileSync('git', args, { cwd, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true });
  const effectiveBase = useMergeBase ? (() => { try { return git('merge-base', base, head).trim(); } catch { return base; } })() : base;
  const branch = process.env.GITHUB_HEAD_REF || (head === 'HEAD' ? (() => { try { return git('rev-parse', '--abbrev-ref', 'HEAD').trim(); } catch { return ''; } })() : '');
  let headSubject = '', parentCount = 0, subjects = [];
  try {
    headSubject = git('show', '-s', '--format=%s', head).trim();
    parentCount = git('rev-list', '--no-walk', '--parents', head).trim().split(/\s+/).length - 1;
    subjects = git('log', '--format=%s', `${effectiveBase}..${head}`).trim().split('\n').filter(s => s && !SYNTHETIC_PR_MERGE.test(s));
  } catch { /* ignore */ }
  const isTrainOrMerge = process.env.DISCIPLINE_SKIP_PR_BUDGET === '1' || /^(?:train|batch)\//i.test(branch) || (process.env.GITHUB_EVENT_NAME === 'push' && subjects.length > 1) || (parentCount >= 2 && !SYNTHETIC_PR_MERGE.test(headSubject)) || subjects.some(s => /^train(?:\([^)]*\))?:/i.test(s));
  const dirCache = new Map();
  const baseDirFiles = (dir) => {
    if (dirCache.has(dir)) return dirCache.get(dir);
    let list = [];
    try { list = git('ls-tree', '--name-only', dir === '.' ? effectiveBase : `${effectiveBase}:${dir}`).trim().split('\n').filter(Boolean); } catch { list = []; }
    dirCache.set(dir, list); return list;
  };
  const showFile = (rev, p) => { try { return git('show', `${rev}:${p}`); } catch { return null; } };
  return { subjects, isTrainOrMerge, baseDirFiles, readBaseFile: (p) => showFile(effectiveBase, p), readHeadFile: (p) => showFile(head, p) };
}

function main() {
  const args = process.argv.slice(2), event = process.env.GITHUB_EVENT_NAME;
  const base = args[0] || process.env.DISCIPLINE_BASE || (event === 'pull_request' ? 'HEAD^1' : 'origin/goat2');
  const head = args[1] || 'HEAD';
  const useMergeBase = !(args[0] || process.env.DISCIPLINE_BASE || event === 'pull_request');
  const range = useMergeBase ? [`${base}...${head}`] : [base, head];
  const rawDiff = execFileSync('git', ['-c', 'core.quotepath=false', '-c', 'diff.renameLimit=0', 'diff', '--find-renames', '--no-ext-diff', '-U0', ...range, '--'], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, windowsHide: true });
  const added = parseDiff(rawDiff), deleted = parseDeletedDiff(rawDiff), cache = new Map();
  let count = 0;
  for (const item of added) {
    if (!cache.has(item.path)) cache.set(item.path, execFileSync('git', ['show', `${head}:${item.path}`], { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 }).split('\n'));
    for (const finding of inspectLine(item.path, item.text, cache.get(item.path)[item.line - 2] || '')) {
      console.error(`${item.path}:${item.line}: ${finding.id}: ${finding.remedy} (${finding.section})`); count++;
    }
  }
  const budget = inspectDiffBudget({ files: diffFileStats(range), addedLines: added, deletedLines: deleted, ...diffContext(base, head, useMergeBase) });
  for (const note of budget.notes) console.log(`discipline: note [${note.id}]: ${note.detail}`);
  for (const f of budget.findings) { console.error(`${f.path}:${f.line}: ${f.id}: ${f.detail}`); count++; }
  console.log(`discipline: ${count} finding(s)`);
  if (count) process.exitCode = 1;
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try { main(); } catch (error) { console.error(`discipline check failed: ${error.message}`); process.exitCode = 1; }
}
