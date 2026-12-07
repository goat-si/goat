import ts from "typescript";
import { isProductionRust, isTestCode, rustProductionMask, scriptKindFor } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

// Exact, reasoned exceptions only. Interactive terminals intentionally create a console;
// Unix-only files are filtered by platform below.
const EXCEPTIONS: Readonly<Record<string, string>> = {
  "crates/goat2-host-cua/src/cua/test_script.rs": "Imported only by cfg(all(test, unix)) in cua/mod.rs",
  "crates/goat2-host-screen/src/screen/test_support.rs": "Test helper that builds the screen test fixture",
  "crates/goat2-host-testkit/src/lib.rs": "Test harness crate, not shipped production",
  "crates/goat2-engine-acp/src/bin/acp_mock_agent.rs": "Fake ACP agent used in tests",
  "apps/desktop/scripts/sign-macos-ad-hoc.ts": "macOS-only signing script",
  "apps/desktop/src/passkeys/MacPasskeyExecutor.ts": "macOS passkey helper",
  "apps/engine-helper/src/engines/cursor/keychain.ts": "macOS security Keychain integration",
};
// Narrow function exceptions: these constructors return a command for an interactive
// pseudo-console or sandbox, whose caller controls Windows creation attributes.
const FUNCTION_EXCEPTIONS: Readonly<Record<string, Readonly<Record<string, string>>>> = {

  "crates/goat2-host-terminal/src/terminal/tui.rs": { cli_command: "Interactive terminal child inherits the pseudo-console" },
  "apps/forge-helper/src/host/process.ts": { waitGroupGone: "Unix process group wait, used only by Unix termination path" },
  "crates/goat2-host-service/src/service/auto_update.rs": { wait_for_unit_end: "systemd unit watcher only used when systemd-run was selected" },
};
const id = "windows-visible-child" as const;
const line = (text: string, offset: number) => text.slice(0, offset).split("\n").length;

// Only predicates that cannot match Windows qualify. Do not infer this from `any(unix, windows)`.
function unixOnlyCfg(predicate: string): boolean {
  const p = predicate.trim();
  if (/^(?:unix|target_family\s*=\s*"unix"|target_os\s*=\s*"(?:linux|macos|ios|android|freebsd|openbsd|netbsd|dragonfly|solaris|illumos|aix)"|not\s*\(\s*windows\s*\))$/u.test(p)) return true;
  if (/^all\s*\(/u.test(p)) return /(?:^|[, (])(?:unix|not\s*\(\s*windows\s*\)|target_os\s*=\s*"(?:linux|macos|ios|android)"|target_family\s*=\s*"unix")\s*(?:,|\))/u.test(p) && !/\bany\s*\(/u.test(p);
  return false;
}

export function maskUnixRustItems(text: string, code: string): string {
  const out = code.split("");
  const attrs = /#(!?)\s*\[\s*cfg\s*\(([^\]]*)\)\s*\]/gu;
  for (const m of text.matchAll(attrs)) {
    if (!m[2] || !unixOnlyCfg(m[2]) || code[m.index] !== "#") continue;
    if (m[1]) return code.replace(/[^\n]/gu, " ");
    const after = (m.index ?? 0) + m[0].length;
    const next = /^(?:\s|#\s*\[[^\]]*\])*/u.exec(code.slice(after));
    const start = after + (next?.[0].length ?? 0);
    const open = code.indexOf("{", start);
    const semi = code.indexOf(";", start);
    const close = code.indexOf("}", start);
    if (close >= 0 && (open < 0 || close < open) && (semi < 0 || close < semi)) continue;
    if (open < 0 || (semi >= 0 && semi < open)) {
      if (semi >= 0) for (let i = (m.index ?? 0); i <= semi; i++) if (out[i] !== "\n") out[i] = " ";
      continue;
    }
    let end = open + 1, depth = 1;
    while (end < code.length && depth) { if (code[end] === "{") depth++; else if (code[end] === "}") depth--; end++; }
    if (depth) continue;
    for (let i = (m.index ?? 0); i < end; i++) if (out[i] !== "\n") out[i] = " ";
  }
  return out.join("");
}

function hiddenForCommand(body: string, offset: number, flavor: "rust" | "go"): boolean {
  const before = body.slice(0, offset);
  const assign = /\b(?:let\s+(?:mut\s+)?)?([A-Za-z_]\w*)\s*(?::[^;=\n]+)?\s*(?::=|=)\s*(?:[A-Za-z_]\w*\s*::\s*)*$/u.exec(before);
  const name = assign?.[1];
  const tail = body.slice(offset);
  const end = tail.indexOf(";");
  const direct = end < 0 ? tail : tail.slice(0, end);
  if (flavor === "rust" && /\.\s*no_console_window(?:_with)?\s*\(|\.\s*creation_flags\s*\([^)]*\b(?:CREATE_NO_WINDOW|0x08000000|0x0800_0000)\b/u.test(direct)) return true;
  if (!name) return false;
  const escaped = name.replace(/[$]/gu, "\\$");
  const matcher = flavor === "go"
    ? new RegExp(`\\bhideWindow\\s*\\(\\s*${escaped}\\s*\\)`, "u")
    : new RegExp(`(?:\\b${escaped}\\s*(?:\\.[^;{}]*?)?\\.\\s*no_console_window(?:_with)?\\s*\\(|\\bno_console_window(?:_with)?\\s*\\(\\s*&(?:mut\\s+)?${escaped}\\b|\\b${escaped}\\s*(?:\\.[^;{}]*?)?\\.\\s*creation_flags\\s*\\([^)]*\\b(?:CREATE_NO_WINDOW|0x08000000|0x0800_0000)\\b)`, "u");
  const match = matcher.exec(tail);
  if (!match) return false;
  return !new RegExp(`\\b${escaped}\\s*(?::=|=(?!=))`, "u").test(tail.slice(0, match.index));
}

function exceptedFunction(file: string, code: string, range: [number, number] | undefined): boolean {
  if (!range || !FUNCTION_EXCEPTIONS[file]) return false;
  const prefix = code.slice(Math.max(0, range[0] - 600), range[0]);
  const declarations = [...prefix.matchAll(/\b(?:fn|func|function)\s+(\w+)/gu)];
  const name = declarations.at(-1)?.[1];
  return name !== undefined && FUNCTION_EXCEPTIONS[file][name] !== undefined;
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
  // This crate drives comparison scenarios and fixtures for both generations of GOAT.
  if (file.startsWith("crates/goat2-parity/") || EXCEPTIONS[file]) return [];
  const findings: RatchetFinding[] = [];
  const exceptionCounts = new Map<string, number>();
  const allowSite = (range: [number, number] | undefined, code: string, offset: number): boolean => {
    if (!exceptedFunction(file, code, range)) return false;
    const source = text.slice(offset, offset + 160);
    if (file.endsWith("sandbox.rs") || file.endsWith("tui.rs")) {
      if (!/^Command\s*::\s*new\s*\(\s*program\s*\)/u.test(source)) return false;
    }
    if (file.endsWith("auto_update.rs") && !/^Command\s*::\s*new\s*\(\s*(?:"systemd-run"|&argv\[0\]|"systemctl")\s*\)/u.test(source)) return false;
    const key = `${file}:${range?.[0]}`;
    const count = exceptionCounts.get(key) ?? 0;
    const cap = file.endsWith("auto_update.rs") ? 2 : 1;
    if (count >= cap) return false;
    exceptionCounts.set(key, count + 1);
    return true;
  };
  const add = (offset: number, detail: string) => findings.push({ ratchet: id, file, line: line(text, offset), detail });
  if (isProductionRust(file)) {
    const code = maskUnixRustItems(text, rustProductionMask(text));
    for (const flag of code.matchAll(/\b(?:creation_flags|no_console_window_with)\s*\([^)]*\b(?:DETACHED_PROCESS|CREATE_NEW_CONSOLE)\b/gu)) {
      add(flag.index, "flag overrides CREATE_NO_WINDOW");
    }
    if (!/\bCommand\s*::\s*new\s*\(/u.test(code)) return findings;
    const ranges = functionRanges(code, /\bfn\s+\w+/gu);
    for (const m of code.matchAll(/\bCommand\s*::\s*new\s*\(/gu)) {
      const range = ranges.filter(([a, b]) => a < (m.index ?? 0) && (m.index ?? 0) < b).sort((a, b) => b[0] - a[0])[0];
      const body = range ? code.slice(...range) : "";
      if (!allowSite(range, code, m.index ?? 0) && (!range || !hiddenForCommand(body, (m.index ?? 0) - range[0], "rust"))) add((m.index ?? 0), "Command::new without console hiding in function");
    }
  } else if (/^pen\/.*\.go$/u.test(file) && !/_test\.go$/u.test(file) && !/_(?:darwin|linux|unix|freebsd|openbsd|netbsd|solaris|aix)\.go$/u.test(file) && !/^\s*\/\/go:build\s+(?:!windows|(?:!?windows\s*&&\s*)?(?:darwin|linux|unix))\b(?![^\n]*\|\|)/mu.test(text)) {
    const code = text.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*|"(?:\\.|[^"\\])*"|`[^`]*`|'(?:\\.|[^'\\])*'/gu, m => m.replace(/[^\n]/gu, " "));
    const ranges = functionRanges(code, /\bfunc(?:\s+(?:\([^)]*\)\s*)?\w+|\s*\()/gu);
    for (const m of code.matchAll(/\bexec\s*\.\s*Command(?:Context)?\s*\(/gu)) {
      const range = ranges.filter(([a, b]) => a < (m.index ?? 0) && (m.index ?? 0) < b).sort((a, b) => b[0] - a[0])[0];
      const goSite = file === "pen/internal/cli/up.go" && /exec\s*\.\s*Command\s*\(\s*exe\s*,\s*"up"\s*,\s*"--(?:spawn-daemon|foreground)"\s*\)/u.test(text.slice(m.index ?? 0, (m.index ?? 0) + 120));
      const enclosing = ranges.find(r => r[0] < (m.index ?? 0) && (m.index ?? 0) < r[1] && /\bfunc\s+(?:startDetachedWithZeroRelay|spawnDetached)\b/u.test(code.slice(Math.max(0, r[0] - 250), r[0])));
      const key = `pen:${enclosing?.[0]}`;
      const allowed = goSite && enclosing !== undefined && !exceptionCounts.has(key);
      if (allowed) exceptionCounts.set(key, 1);
      if (!allowed && (!range || !hiddenForCommand(code.slice(...range), (m.index ?? 0) - range[0], "go"))) add((m.index ?? 0), "exec.Command without hideWindow in function");
    }
  } else if (/^apps\/.*\.[cm]?[jt]sx?$/u.test(file) && !isTestCode(file) && !/\/(?:node_modules|dist|build|generated|v1|test-fixtures)\//u.test(file)) {
    const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
    const names = new Map<string, string>(), namespaces = new Set<string>();
    const methods = /^(?:spawn|spawnSync|exec|execSync|execFile|execFileSync|fork)$/u;
    for (const s of source.statements) if (ts.isImportDeclaration(s) && ts.isStringLiteral(s.moduleSpecifier) && /^(?:node:)?child_process$/u.test(s.moduleSpecifier.text)) {
      const b = s.importClause?.namedBindings;
      if (b && ts.isNamespaceImport(b)) namespaces.add(b.name.text);
      if (b && ts.isNamedImports(b)) for (const e of b.elements) if (methods.test((e.propertyName ?? e.name).text)) names.set(e.name.text, (e.propertyName ?? e.name).text);
      if (s.importClause?.name) namespaces.add(s.importClause.name.text);
    }
    const options = new Map<string, ts.Expression>();
    const safeBooleanKeys = new Set<string>();
    const mutated = new Set<string>();
    const declared = new Set<string>();
    const gather = (n: ts.Node): void => {
      if (ts.isVariableDeclaration(n) && n.initializer) {
        const init = n.initializer;
        if (ts.isIdentifier(n.name)) {
          if (declared.has(n.name.text)) mutated.add(n.name.text);
          declared.add(n.name.text);
          if (ts.isVariableDeclarationList(n.parent) && (n.parent.flags & ts.NodeFlags.Const) !== 0) options.set(n.name.text, init);
        }
        if (ts.isCallExpression(init) && ts.isIdentifier(init.expression) && init.expression.text === "require" && init.arguments.length === 1 && init.arguments[0] && ts.isStringLiteral(init.arguments[0]) && /^(?:node:)?child_process$/u.test(init.arguments[0].text)) {
          if (ts.isIdentifier(n.name)) namespaces.add(n.name.text);
          else if (ts.isObjectBindingPattern(n.name)) for (const e of n.name.elements) if (ts.isIdentifier(e.name) && methods.test((e.propertyName ?? e.name).getText(source))) names.set(e.name.text, (e.propertyName ?? e.name).getText(source));
        }
      }
      if (ts.isPropertySignature(n) && n.name && n.type && (n.type.kind === ts.SyntaxKind.BooleanKeyword || n.type.kind === ts.SyntaxKind.TrueKeyword)) safeBooleanKeys.add(n.name.getText(source));
      if (ts.isBinaryExpression(n) && n.operatorToken.kind >= ts.SyntaxKind.FirstAssignment && n.operatorToken.kind <= ts.SyntaxKind.LastAssignment && ts.isPropertyAccessExpression(n.left) && ts.isIdentifier(n.left.expression)) mutated.add(n.left.expression.text);
      ts.forEachChild(n, gather);
    };
    gather(source);
    const isHidden = (a: ts.Expression): boolean => {
      if (ts.isIdentifier(a)) { const value = options.get(a.text); return !mutated.has(a.text) && value !== undefined && ts.isObjectLiteralExpression(value) && isHidden(value); }
      if (!ts.isObjectLiteralExpression(a)) return false;
      let hidden = false;
      for (const p of a.properties) {
        if (ts.isSpreadAssignment(p)) {
          const e = p.expression;
          const harmless = ts.isParenthesizedExpression(e) && ts.isConditionalExpression(e.expression) && ts.isObjectLiteralExpression(e.expression.whenTrue) && ts.isObjectLiteralExpression(e.expression.whenFalse) && [...e.expression.whenTrue.properties, ...e.expression.whenFalse.properties].every(prop => ts.isPropertyAssignment(prop) && prop.name.getText(source) !== "windowsHide" && safeBooleanKeys.has(prop.name.getText(source)));
          if (!harmless) hidden = false;
        }
        else if (ts.isPropertyAssignment(p) && p.name.getText(source).replace(/^["']|["']$/gu, "") === "windowsHide") hidden = p.initializer.kind === ts.SyntaxKind.TrueKeyword;
      }
      return hidden;
    };
    const windowsCondition = (condition: ts.Expression): boolean | undefined => {
      if (!ts.isBinaryExpression(condition)) return undefined;
      const op = condition.operatorToken.kind;
      if (op === ts.SyntaxKind.BarBarToken && (windowsCondition(condition.left) === true || windowsCondition(condition.right) === true)) return true;
      if (op === ts.SyntaxKind.AmpersandAmpersandToken && (windowsCondition(condition.left) === false || windowsCondition(condition.right) === false)) return false;
      const parts = [condition.left, condition.right];
      if (!parts.some(x => x.getText(source) === "process.platform") || !parts.some(x => ts.isStringLiteral(x) && x.text === "win32")) return undefined;
      if (op === ts.SyntaxKind.EqualsEqualsEqualsToken || op === ts.SyntaxKind.EqualsEqualsToken) return true;
      if (op === ts.SyntaxKind.ExclamationEqualsEqualsToken || op === ts.SyntaxKind.ExclamationEqualsToken) return false;
      return undefined;
    };
    const unixOnly = (n: ts.Node): boolean => {
      for (let child = n, parent = n.parent; parent; child = parent, parent = parent.parent) {
        if (ts.isIfStatement(parent)) { const win = windowsCondition(parent.expression); if (win !== undefined && ((child === parent.thenStatement && !win) || (child === parent.elseStatement && win))) return true; }
        if (ts.isConditionalExpression(parent)) { const win = windowsCondition(parent.condition); if (win !== undefined && ((child === parent.whenTrue && !win) || (child === parent.whenFalse && win))) return true; }
        if (ts.isBlock(parent)) {
          const pos = parent.statements.findIndex(s => s === child);
          if (pos >= 0 && parent.statements.slice(0, pos).some(s => ts.isIfStatement(s) && windowsCondition(s.expression) === true && !s.elseStatement && (ts.isReturnStatement(s.thenStatement) || (ts.isBlock(s.thenStatement) && s.thenStatement.statements.some(ts.isReturnStatement))))) return true;
        }
        if (ts.isFunctionLike(parent)) break;
      }
      return false;
    };
    const visit = (n: ts.Node) => {
      if (ts.isCallExpression(n)) {
        const e = n.expression;
        const name = ts.isIdentifier(e) ? names.get(e.text) : ts.isPropertyAccessExpression(e) && ts.isIdentifier(e.expression) && namespaces.has(e.expression.text) && methods.test(e.name.text) ? e.name.text : undefined;
        const fn = ts.findAncestor(n, ts.isFunctionDeclaration);
        const allowed = fn?.name && FUNCTION_EXCEPTIONS[file]?.[fn.name.text] && n.arguments[0] && ts.isStringLiteral(n.arguments[0]) && n.arguments[0].text === "/bin/ps";
        const slots = name === "exec" || name === "execSync" ? [1] : [1, 2];
        if (name && !allowed && !unixOnly(n) && !slots.some(i => n.arguments[i] !== undefined && isHidden(n.arguments[i]))) add(n.getStart(source), `${name} without windowsHide: true`);
      }
      ts.forEachChild(n, visit);
    };
    visit(source);
  }
  return findings;
}
