import ts from "typescript";
import { isProductionRust, isTestCode, rustProductionMask, scriptKindFor } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

// Exact, reasoned exceptions only. Interactive terminals intentionally create a console;
// Unix-only files are filtered by platform below.
const EXCEPTIONS: Readonly<Record<string, string>> = {};
const id = "windows-visible-child" as const;
const line = (text: string, offset: number) => text.slice(0, offset).split("\n").length;

// Only predicates that cannot match Windows qualify. Do not infer this from `any(unix, windows)`.
function unixOnlyCfg(predicate: string): boolean {
  const p = predicate.trim();
  if (/^(?:unix|target_family\s*=\s*"unix"|target_os\s*=\s*"(?:linux|macos|ios|android|freebsd|openbsd|netbsd|dragonfly|solaris|illumos|aix)"|not\s*\(\s*windows\s*\))$/u.test(p)) return true;
  if (/^all\s*\(/u.test(p)) return /(?:^|[, (])(?:unix|not\s*\(\s*windows\s*\)|target_os\s*=\s*"(?:linux|macos|ios|android)"|target_family\s*=\s*"unix")\s*(?:,|\))/u.test(p) && !/\bany\s*\(/u.test(p);
  return false;
}

function maskUnixRustItems(text: string, code: string): string {
  const out = code.split("");
  const attrs = /#(!?)\s*\[\s*cfg\s*\(([^\]]*)\)\s*\]/gu;
  for (const m of text.matchAll(attrs)) {
    if (!unixOnlyCfg(m[2]) || code.slice((m.index ?? 0), (m.index ?? 0) + 1) !== "#") continue;
    if (m[1]) return code.replace(/[^\n]/gu, " ");
    const after = (m.index ?? 0) + m[0].length;
    const next = /^(?:\s|#\s*\[[^\]]*\])*\s*(?:(?:pub(?:\s*\([^)]*\))?|async|unsafe|const)\s+)*(?:mod|fn|impl)\b/u.exec(code.slice(after));
    if (!next) continue;
    const open = code.indexOf("{", after + next[0].length);
    const semi = code.indexOf(";", after + next[0].length);
    if (open < 0 || (semi >= 0 && semi < open)) continue;
    let end = open + 1, depth = 1;
    while (end < code.length && depth) { if (code[end] === "{") depth++; else if (code[end] === "}") depth--; end++; }
    if (depth) continue;
    for (let i = (m.index ?? 0); i < end; i++) if (out[i] !== "\n") out[i] = " ";
  }
  return out.join("");
}

function functionRanges(code: string, pattern: RegExp): Array<[number, number]> {
  const ranges: Array<[number, number]> = [];
  for (const match of code.matchAll(pattern)) {
    const start = (match.index ?? 0);
    const open = code.indexOf("{", start + match[0].length);
    if (open < 0) continue;
    const semi = code.indexOf(";", start + match[0].length);
    if (semi !== -1 && semi < open) continue;
    let depth = 1, end = open + 1;
    while (end < code.length && depth) { if (code[end] === "{") depth++; else if (code[end] === "}") depth--; end++; }
    if (depth) throw new Error("unterminated function body");
    ranges.push([open, end]);
  }
  return ranges;
}

export function windowsSpawnFindings(file: string, text: string): RatchetFinding[] {
  if (EXCEPTIONS[file]) return [];
  const findings: RatchetFinding[] = [];
  const add = (offset: number, detail: string) => findings.push({ ratchet: id, file, line: line(text, offset), detail });
  if (isProductionRust(file)) {
    const code = maskUnixRustItems(text, rustProductionMask(text));
    if (!/\bCommand\s*::\s*new\s*\(/u.test(code)) return findings;
    const ranges = functionRanges(code, /\bfn\s+\w+/gu);
    for (const m of code.matchAll(/\bCommand\s*::\s*new\s*\(/gu)) {
      const range = ranges.filter(([a, b]) => a < (m.index ?? 0) && (m.index ?? 0) < b).sort((a, b) => b[0] - a[0])[0];
      const body = range ? code.slice(...range) : "";
      if (!/\bno_console_window\s*\(|\bcreation_flags\s*\(\s*(?:CREATE_NO_WINDOW|0x08000000|0x0800_0000)\b/u.test(body)) add((m.index ?? 0), "Command::new without console hiding in function");
    }
  } else if (/^pen\/.*\.go$/u.test(file) && !/_test\.go$/u.test(file) && !/_(?:darwin|linux|unix|freebsd|openbsd|netbsd|solaris|aix)\.go$/u.test(file) && !/^\s*\/\/go:build\s+(?:!windows|(?:!?windows\s*&&\s*)?(?:darwin|linux|unix))\b(?![^\n]*\|\|)/mu.test(text)) {
    const code = text.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*|"(?:\\.|[^"\\])*"|`[^`]*`|'(?:\\.|[^'\\])*'/gu, m => m.replace(/[^\n]/gu, " "));
    const ranges = functionRanges(code, /\bfunc(?:\s+(?:\([^)]*\)\s*)?\w+|\s*\()/gu);
    for (const m of code.matchAll(/\bexec\s*\.\s*Command(?:Context)?\s*\(/gu)) {
      const range = ranges.filter(([a, b]) => a < (m.index ?? 0) && (m.index ?? 0) < b).sort((a, b) => b[0] - a[0])[0];
      if (!range || !/\bhideWindow\s*\(/u.test(code.slice(...range))) add((m.index ?? 0), "exec.Command without hideWindow in function");
    }
  } else if (/^apps\/.*\.[cm]?[jt]sx?$/u.test(file) && !isTestCode(file) && !/\/(?:node_modules|dist|build|generated|v1|test-fixtures)\//u.test(file)) {
    const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
    const names = new Set<string>(), namespaces = new Set<string>();
    for (const s of source.statements) if (ts.isImportDeclaration(s) && ts.isStringLiteral(s.moduleSpecifier) && /^(?:node:)?child_process$/u.test(s.moduleSpecifier.text)) {
      const b = s.importClause?.namedBindings;
      if (b && ts.isNamespaceImport(b)) namespaces.add(b.name.text);
      if (b && ts.isNamedImports(b)) for (const e of b.elements) if (/^(?:spawn|spawnSync|exec|execSync|execFile|execFileSync|fork)$/u.test((e.propertyName ?? e.name).text)) names.add(e.name.text);
      if (s.importClause?.name) namespaces.add(s.importClause.name.text);
    }
    const visit = (n: ts.Node) => {
      if (ts.isCallExpression(n)) {
        const e = n.expression;
        const name = ts.isIdentifier(e) && names.has(e.text) ? e.text : ts.isPropertyAccessExpression(e) && ts.isIdentifier(e.expression) && namespaces.has(e.expression.text) && /^(?:spawn|spawnSync|exec|execSync|execFile|execFileSync|fork)$/u.test(e.name.text) ? e.name.text : undefined;
        if (name && !n.arguments.some(a => ts.isObjectLiteralExpression(a) && a.properties.some(p => ts.isPropertyAssignment(p) && p.name.getText(source) === "windowsHide" && p.initializer.kind === ts.SyntaxKind.TrueKeyword))) add(n.getStart(source), `${name} without windowsHide: true`);
      }
      ts.forEachChild(n, visit);
    };
    visit(source);
  }
  return findings;
}
