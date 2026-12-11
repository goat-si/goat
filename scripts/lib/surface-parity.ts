// Surface parity gates (devlog docs/design/devlog/2026-12-11-surface-parity-gates.md): pure checks over file texts and
// diffs. scripts/check-surface-parity.ts reads the repository and scripts/surface-parity.json and prints the findings.
// Node built-ins only (Repo Hygiene runs it without pnpm install).

export type GateId = "shared-core" | "capabilities" | "paired-diff" | "golden" | "exhaustive";

export interface Finding {
  readonly gate: GateId;
  readonly where: string;
  readonly message: string;
}

// ---------- Code-only text and the shared core's reach ----------

const LINE_COMMENT = /^\/\//;

/** The text with comments, type aliases and interfaces blanked (newlines and columns kept), so only value code remains. */
export function codeOnly(text: string): string {
  const out = text.split("");
  const blank = (from: number, to: number) => {
    for (let k = from; k < to && k < out.length; k++) if (out[k] !== "\n") out[k] = " ";
  };
  for (let i = 0; i < text.length; ) {
    const c = text[i] ?? "";
    if (c === "/" && (text[i + 1] === "/" || text[i + 1] === "*")) {
      const end = LINE_COMMENT.test(text.slice(i, i + 2)) ? text.indexOf("\n", i) : text.indexOf("*/", i + 2) + 2;
      const stop = end <= 1 ? text.length : end;
      blank(i, stop);
      i = stop;
    } else if (QUOTES.includes(c)) i = skipQuoted(text, i);
    else i++;
  }
  const code = out.join("");
  const declaration = /^[ \t]*(?:export[ \t]+)?(?:declare[ \t]+)?(type[ \t]+[A-Za-z_$][\w$]*|interface[ \t]+[A-Za-z_$][\w$]*)/gm;
  for (const m of code.matchAll(declaration)) {
    const start = m.index ?? 0;
    let end = -1;
    if ((m[1] ?? "").startsWith("interface")) {
      const open = code.indexOf("{", start);
      end = open < 0 ? -1 : matchBrace(code, open);
    } else {
      let depth = 0;
      for (let i = start; i < code.length; ) {
        const c = code[i] ?? "";
        if (QUOTES.includes(c)) {
          i = skipQuoted(code, i);
          continue;
        }
        if (c === "(" || c === "[" || c === "{") depth++;
        else if (c === ")" || c === "]" || c === "}") depth--;
        else if (c === ";" && depth <= 0) {
          end = i + 1;
          break;
        }
        i++;
      }
    }
    if (end > start) blank(start, end);
  }
  return out.join("");
}

const KEYWORDS = new Set(["if", "for", "while", "switch", "catch", "return", "function", "with", "else", "do", "try", "new", "await", "typeof", "constructor"]);
const DECL_PATTERNS = [
  /^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\*?\s+([A-Za-z_$][\w$]*)/,
  /^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)/,
  /^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)/,
  /^\s*(?:(?:public|private|protected|static|async|override|readonly|get|set)\s+)*\*?([A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\s*\([^;]*\)\s*(?::[^;=]*)?\{/,
  /^\s*([A-Za-z_$][\w$]*)\s*:\s*(?:async\s+)?(?:function\b|(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*(?::[^=]*)?=>)/,
];

/** The name a line declares, and whether it is a binding (function, const/let/var) or a class, method or property. */
function declaredOn(line: string): { readonly name: string; readonly binding: boolean } | undefined {
  for (const [index, pattern] of DECL_PATTERNS.entries()) {
    const name = pattern.exec(line)?.[1];
    if (name && !KEYWORDS.has(name)) return { name, binding: index < 2 };
  }
  return undefined;
}

const IDENTIFIER = /[A-Za-z_$][\w$]*/g;

/** Which declarations of the shared core hold each string literal, and which declarations each one names. */
export interface SharedReach {
  readonly owners: ReadonlyMap<string, ReadonlySet<string>>;
  readonly calls: ReadonlyMap<string, ReadonlySet<string>>;
  readonly declared: ReadonlySet<string>;
  /**
   * Declarations a surface can name: top-level ones, and class or object members at any depth. A function's local
   * binding (const blocked = ... inside a method) is reached only through its function, never by a surface that
   * happens to read a property of the same name.
   */
  readonly entries: ReadonlySet<string>;
}

/** "" owns code at module level, outside any declaration. */
export function indexSharedReach(files: readonly SourceFile[]): SharedReach {
  const owners = new Map<string, Set<string>>();
  const calls = new Map<string, Set<string>>();
  const declared = new Set<string>();
  const entries = new Set<string>();
  for (const file of files) {
    const stack: Array<{ readonly indent: number; readonly name: string }> = [];
    for (const line of codeOnly(file.text).split("\n")) {
      const content = line.trim();
      if (content.length === 0) continue;
      const indent = line.length - line.trimStart().length;
      while (stack.length > 0 && (stack[stack.length - 1]?.indent ?? 0) >= indent && !/^[)\]}]/.test(content)) stack.pop();
      const declaration = declaredOn(line);
      if (declaration !== undefined) {
        declared.add(declaration.name);
        if (!declaration.binding || stack.length === 0) entries.add(declaration.name);
        stack.push({ indent, name: declaration.name });
      }
      const owner = stack[stack.length - 1]?.name ?? "";
      for (const literal of stringLiterals(line)) {
        let set = owners.get(literal);
        if (!set) owners.set(literal, (set = new Set()));
        set.add(owner);
      }
      let named = calls.get(owner);
      if (!named) calls.set(owner, (named = new Set()));
      for (const m of line.matchAll(IDENTIFIER)) named.add(m[0]);
    }
  }
  return { owners, calls, declared, entries };
}

/** The shared declarations a surface reaches: those its code names, and everything they name in turn. */
export function reachedDeclarations(reach: SharedReach, surfaceIdentifiers: ReadonlySet<string>): Set<string> {
  const reached = new Set<string>([""]);
  const queue: string[] = [];
  for (const name of reach.entries) if (surfaceIdentifiers.has(name)) queue.push(name);
  while (queue.length > 0) {
    const name = queue.pop() ?? "";
    if (reached.has(name)) continue;
    reached.add(name);
    for (const next of reach.calls.get(name) ?? []) if (reach.declared.has(next) && !reached.has(next)) queue.push(next);
  }
  return reached;
}

export function identifiers(text: string, into: Set<string> = new Set()): Set<string> {
  for (const m of text.matchAll(IDENTIFIER)) into.add(m[0]);
  return into;
}

const PROPERTY_ACCESS = /(?:\.|\?\.)\s*([A-Za-z_$][\w$]*)/g;
const MODULE_SPECIFIERS = /\b(?:import|export)\s+(?:type\s+)?\{([^}]*)\}/g;
const DEFAULT_IMPORT = /\bimport\s+(?:type\s+)?([A-Za-z_$][\w$]*)\s*(?:,|\s+from\b)/g;

/**
 * Names a surface can only mean as the shared core's: members it reads through a property (client.measureStorage) and
 * names it imports or re-exports. A same-named local function or variable never counts as reaching the shared one.
 */
export function referencedNames(code: string, into: Set<string> = new Set()): Set<string> {
  for (const m of code.matchAll(PROPERTY_ACCESS)) into.add(m[1] ?? "");
  for (const m of code.matchAll(MODULE_SPECIFIERS)) {
    for (const part of (m[1] ?? "").split(",")) {
      const name = part.trim().replace(/^type\s+/, "").split(/\s+as\s+/)[0]?.trim();
      if (name) into.add(name);
    }
  }
  for (const m of code.matchAll(DEFAULT_IMPORT)) into.add(m[1] ?? "");
  return into;
}

export interface SourceFile {
  readonly path: string;
  readonly text: string;
}

/** Tests, test helpers and fixtures: never production evidence, never a fork, never a paired-diff trigger. */
export const TEST_PATH =
  /(?:^|\/)(?:__tests__|__mocks__|testing|tests?|e2e|fixtures|test-fixtures|test-utils)\/|[._-](?:test|tests|spec)\.[^/]+$|_test\.go$|_tests?\.rs$/;

const SOURCE_PATH = /\.(?:[cm]?[jt]sx?)$/;

export function isProductionSource(path: string): boolean {
  return SOURCE_PATH.test(path) && !TEST_PATH.test(path) && !path.endsWith(".d.ts");
}

export function lineOf(text: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index && i < text.length; i++) if (text.charCodeAt(i) === 10) line++;
  return line;
}

/** Index after the string literal (or template text) that starts at text[i]. In Rust a lone ' starts a lifetime. */
function skipQuoted(text: string, i: number, rust = false): number {
  const quote = text[i];
  if (rust && quote === "'") {
    const char = /^'(?:\\.[^']*|[^\\'])'/.exec(text.slice(i, i + 12));
    return i + (char ? char[0].length : 1);
  }
  let j = i + 1;
  while (j < text.length && text[j] !== quote) j += text[j] === "\\" ? 2 : 1;
  return j + 1;
}

// ---------- 1. Shared-core single source of truth ----------

export interface SharedCoreEntry {
  readonly id: string;
  /** The one module that declares the symbols, or null while the copies wait for a shared home. */
  readonly owner: string | null;
  readonly symbols: readonly string[];
  readonly pending?: string;
}

export interface ForkBaselineEntry {
  readonly entry: string;
  readonly file: string;
  readonly symbol: string;
  readonly note?: string;
}

export interface SharedCoreManifest {
  readonly scanRoots: readonly string[];
  readonly entries: readonly SharedCoreEntry[];
  readonly baseline: readonly ForkBaselineEntry[];
}

const DECLARATION =
  /^[ \t]*(?:export[ \t]+)?(?:default[ \t]+)?(?:declare[ \t]+)?(?:async[ \t]+)?(?:function\*?|const|let|var|class|enum)[ \t]+([A-Za-z_$][\w$]*)/gm;
const CLIENT_IMPORT = /import\s+(?:type\s+)?\{([^}]*)\}\s*from\s*["']@goat2\/client(?:\/[^"']*)?["']/g;

/** Names a file declares at the start of a line (functions, classes, enums, const/let/var). */
export function declaredNames(text: string): Array<{ readonly name: string; readonly line: number }> {
  const out: Array<{ readonly name: string; readonly line: number }> = [];
  let line = 1;
  let counted = 0;
  for (const m of text.matchAll(DECLARATION)) {
    const index = m.index ?? 0;
    for (; counted < index; counted++) if (text.charCodeAt(counted) === 10) line++;
    out.push({ name: m[1] ?? "", line });
  }
  return out;
}

/** The original names a file imports from @goat2/client (any entry point), aliases resolved. */
export function namesImportedFromClient(text: string): Set<string> {
  const names = new Set<string>();
  for (const m of text.matchAll(CLIENT_IMPORT)) {
    for (const part of (m[1] ?? "").split(",")) {
      const original = part.trim().replace(/^type\s+/, "").split(/\s+as\s+/)[0]?.trim();
      if (original) names.add(original);
    }
  }
  return names;
}

export interface GateResult {
  readonly findings: Finding[];
  readonly notes: string[];
}

export function checkSharedCore(manifest: SharedCoreManifest, owners: readonly SourceFile[], scanned: readonly SourceFile[]): GateResult {
  const findings: Finding[] = [];
  const notes: string[] = [];
  const where = "scripts/surface-parity.json";
  const entryBySymbol = new Map<string, SharedCoreEntry>();
  for (const entry of manifest.entries) {
    for (const symbol of entry.symbols) {
      if (entryBySymbol.has(symbol)) findings.push({ gate: "shared-core", where, message: symbol + " is listed under two shared-core entries" });
      entryBySymbol.set(symbol, entry);
    }
    if (entry.owner === null) {
      if (!entry.pending || entry.pending.trim().length < 10) {
        findings.push({ gate: "shared-core", where, message: entry.id + ": an entry without an owner needs a pending reason" });
      }
      continue;
    }
    const owner = owners.find((file) => file.path === entry.owner);
    const declared = new Set(owner ? declaredNames(owner.text).map((d) => d.name) : []);
    for (const symbol of entry.symbols) {
      if (!declared.has(symbol)) {
        findings.push({
          gate: "shared-core",
          where: entry.owner,
          message: entry.id + ": the owner no longer declares " + symbol + "; move the entry in scripts/surface-parity.json with the symbol",
        });
      }
    }
  }
  const baseline = new Set(manifest.baseline.map((b) => b.entry + "|" + b.file + "|" + b.symbol));
  const seen = new Set<string>();
  for (const file of scanned) {
    if (!isProductionSource(file.path)) continue;
    const imported = namesImportedFromClient(file.text);
    for (const { name, line } of declaredNames(file.text)) {
      const entry = entryBySymbol.get(name);
      if (!entry || file.path === entry.owner) continue;
      // A same-named wrapper that delegates to the shared symbol keeps one source of truth.
      if (entry.owner !== null && imported.has(name)) continue;
      const key = entry.id + "|" + file.path + "|" + name;
      seen.add(key);
      if (baseline.has(key)) continue;
      findings.push({
        gate: "shared-core",
        where: file.path + ":" + line,
        message:
          "declares " + name + " again (" + entry.id + "). " +
          (entry.owner === null
            ? "It has no shared home yet (" + (entry.pending ?? "") + "): reuse an existing declaration or move it into @goat2/client first."
            : "Import it from @goat2/client (" + entry.owner + "), or wrap that import under the same name.") +
          " New forks never join the baseline.",
      });
    }
  }
  for (const b of manifest.baseline) {
    if (!seen.has(b.entry + "|" + b.file + "|" + b.symbol)) {
      notes.push("shared-core: baseline fork " + b.symbol + " in " + b.file + " is gone; remove it from scripts/surface-parity.json");
    }
  }
  return { findings, notes };
}

// ---------- 2. Cross-surface capability manifest ----------

export interface CapabilityContract {
  readonly prefix: string;
  readonly file: string;
  readonly typeName: string;
}

export interface CapabilityManifest {
  readonly contracts: readonly CapabilityContract[];
  readonly shared: readonly string[];
  readonly surfaces: Readonly<Record<string, readonly string[]>>;
  readonly exclude: readonly string[];
  readonly trackedBaselineMax: number;
  readonly operations: Readonly<Record<string, Readonly<Record<string, string>>>>;
}

/** The discriminant of each top-level member of an exported union type, and how many members carry none. */
export function unionMembers(text: string, typeName: string): { readonly tags: string[]; readonly untagged: number } {
  const head = "export type " + typeName + " =";
  const start = text.indexOf(head);
  if (start < 0) return { tags: [], untagged: 0 };
  const tags: string[] = [];
  let untagged = 0;
  let depth = 0;
  let member = "";
  for (let i = start + head.length; i < text.length; ) {
    const c = text[i] ?? "";
    if (c === "/" && (text[i + 1] === "/" || text[i + 1] === "*")) {
      const end = text[i + 1] === "/" ? text.indexOf("\n", i) : text.indexOf("*/", i + 2) + 1;
      i = end <= 0 ? text.length : end + 1;
      continue;
    }
    if (c === '"' || c === "'") {
      const end = skipQuoted(text, i);
      if (depth === 1) member += text.slice(i, end);
      i = end;
      continue;
    }
    if (c === "{") {
      if (depth === 0) member = "";
      depth++;
    } else if (c === "}") {
      depth--;
      if (depth === 0) {
        const tag = /(?:^|[\s,;])(?:"type"|'type'|type)\??\s*:\s*["']([^"']+)["']/.exec(member)?.[1];
        if (tag === undefined) untagged++;
        else if (!tags.includes(tag)) tags.push(tag);
      }
    } else if (c === ";" && depth === 0) break;
    else if (depth === 0 && /[A-Za-z_$]/.test(c)) {
      // A named member (| NewFrame) carries no literal tag here: count it so the caller fails closed.
      const word = /^[A-Za-z_$][\w$.]*/.exec(text.slice(i))?.[0] ?? c;
      untagged++;
      i += word.length;
      continue;
    } else if (depth === 1) member += c;
    i++;
  }
  return { tags, untagged };
}

/** The discriminants of an exported union type's top-level members (nested "type" fields are skipped). */
export function topLevelUnionTags(text: string, typeName: string): string[] {
  return unionMembers(text, typeName).tags;
}

/** Every lowercase identifier-like string literal in a text, in any quote style. */
export function stringLiterals(text: string, into: Set<string> = new Set()): Set<string> {
  for (const m of text.matchAll(/(["'`])([a-z][a-z0-9_]*)\1/g)) into.add(m[2] ?? "");
  return into;
}

export interface CapabilityEvidence {
  /** Operations the shared core names anywhere (backs a "shared" claim). */
  readonly shared: ReadonlySet<string>;
  /** Operations the shared core names inside declarations this surface reaches. */
  readonly sharedBySurface: Readonly<Record<string, ReadonlySet<string>>>;
  readonly bySurface: Readonly<Record<string, ReadonlySet<string>>>;
}

const NA = /^na:\s*\S.{7,}$/;
const TRACKED = /^tracked:(?:#\d+|https:\/\/\S+|baseline)$/;

export interface CapabilityResult extends GateResult {
  readonly trackedBaseline: number;
}

export function checkCapabilities(manifest: CapabilityManifest, operations: readonly string[], evidence: CapabilityEvidence): CapabilityResult {
  const findings: Finding[] = [];
  const notes: string[] = [];
  const where = "scripts/surface-parity.json";
  const surfaces = Object.keys(manifest.surfaces);
  const known = new Set(operations);
  let trackedBaseline = 0;
  for (const [op, classes] of Object.entries(manifest.operations)) {
    for (const [surface, value] of Object.entries(classes)) {
      if (!surfaces.includes(surface)) {
        findings.push({ gate: "capabilities", where, message: op + ": unknown surface " + surface + " (surfaces: " + surfaces.join(", ") + ")" });
      } else if (!(value === "shared" || value === "implemented" || NA.test(value) || TRACKED.test(value))) {
        findings.push({ gate: "capabilities", where, message: op + "." + surface + ": " + JSON.stringify(value) + " is not shared, implemented, na:<reason> or tracked:<#issue|url>" });
      }
      if (value === "tracked:baseline") trackedBaseline++;
    }
    if (!known.has(op)) notes.push("capabilities: " + op + " is classified but not in the contracts (stale, or its change has not landed yet)");
  }
  for (const op of operations) {
    const tag = op.slice(op.indexOf(":") + 1);
    const classes = manifest.operations[op] ?? {};
    for (const surface of surfaces) {
      const value = classes[surface];
      const shared = evidence.sharedBySurface[surface]?.has(tag) ?? false;
      const present = shared || (evidence.bySurface[surface]?.has(tag) ?? false);
      if (value === undefined) {
        if (!present) {
          findings.push({
            gate: "capabilities",
            where,
            message:
              op + " has no " + surface + " implementation (no reference in " + (manifest.surfaces[surface] ?? []).join(", ") +
              ", and no @goat2/client code it reaches names it). Implement it there or in @goat2/client code that surface calls, or classify operations[" +
              JSON.stringify(op) + "]." + surface + " as na:<reason> or tracked:#<issue>.",
          });
        }
      } else if (value === "shared" && !evidence.shared.has(tag)) {
        findings.push({ gate: "capabilities", where, message: op + "." + surface + " says shared but the shared core never names " + JSON.stringify(tag) });
      } else if (value === "implemented" && !present) {
        findings.push({ gate: "capabilities", where, message: op + "." + surface + " says implemented but no " + surface + " source references " + JSON.stringify(tag) });
      } else if (value.startsWith("tracked:") && present) {
        notes.push("capabilities: " + op + "." + surface + " (" + value + ") now has an implementation; drop the entry");
      }
    }
  }
  if (trackedBaseline > manifest.trackedBaselineMax) {
    findings.push({
      gate: "capabilities",
      where,
      message: trackedBaseline + " tracked:baseline gaps exceed trackedBaselineMax " + manifest.trackedBaselineMax + ": a new gap needs na:<reason> or tracked:#<issue>, never the baseline",
    });
  } else if (trackedBaseline < manifest.trackedBaselineMax) {
    notes.push("capabilities: lower trackedBaselineMax to " + trackedBaseline + " in scripts/surface-parity.json");
  }
  return { findings, notes, trackedBaseline };
}

// ---------- 3. Paired surface diff ----------

export interface PairedMember {
  readonly surface: string;
  readonly paths: readonly string[];
  /** false: a change here satisfies the domain but never starts it (a client counterpart of a host rule). */
  readonly trigger?: boolean;
  /** Only changed lines matching this pattern count (keeps label or UI edits out of a policy domain). */
  readonly focus?: string;
  /** Declarations whose whole body (or statement) counts: a change anywhere inside them starts the domain. */
  readonly scopes?: readonly string[];
}

export interface PairedDomain {
  readonly id: string;
  readonly description: string;
  readonly members: readonly PairedMember[];
  readonly checklist: readonly string[];
}

export interface ChangedFile {
  readonly path: string;
  readonly lines: readonly string[];
  /** For each changed line, its line number: in the new file for an added line, in the old file for a removed one. */
  readonly positions?: readonly number[];
  /** For each changed line, whether it was removed (measured against the base version). */
  readonly removed?: readonly boolean[];
  /** The base version's path when the file was renamed (its removed lines are measured there). */
  readonly basePath?: string;
}

/** Files and their added or removed lines from git diff -U0 (a rename reads as its new path; headers never as content). */
export function parseUnifiedDiff(diff: string): ChangedFile[] {
  const files: Array<{ path: string; lines: string[]; positions: number[]; removed: boolean[]; basePath?: string }> = [];
  let current: { path: string; lines: string[]; positions: number[]; removed: boolean[]; basePath?: string } | undefined;
  let inHunk = false;
  let nextNew = 0;
  let nextOld = 0;
  for (const line of diff.split("\n")) {
    if (line.startsWith("diff --git ")) {
      const m = / b\/(.*)$/.exec(line);
      current = { path: m?.[1] ?? "", lines: [], positions: [], removed: [] };
      files.push(current);
      inHunk = false;
    } else if (!current) {
      continue;
    } else if (line.startsWith("@@")) {
      inHunk = true;
      nextOld = Number(/-(\d+)/.exec(line)?.[1] ?? "0");
      nextNew = Number(/\+(\d+)/.exec(line)?.[1] ?? "0");
    } else if (!inHunk) {
      if (line.startsWith("+++ b/")) current.path = line.slice(6);
      else if (line.startsWith("rename to ")) current.path = line.slice(10);
      else if (line.startsWith("rename from ")) current.basePath = line.slice(12);
    } else if (line.startsWith("+")) {
      current.lines.push(line.slice(1));
      current.positions.push(nextNew++);
      current.removed.push(false);
    } else if (line.startsWith("-")) {
      current.lines.push(line.slice(1));
      current.positions.push(nextOld++);
      current.removed.push(true);
    }
  }
  return files;
}

const HASH_COMMENT = /\.(?:py|sh|bash|toml|ya?ml)$/;

function isCommentOrBlank(path: string, raw: string): boolean {
  const line = raw.trim();
  return line.length === 0 || /^(?:\/\/|\/\*|\*)/.test(line) || (HASH_COMMENT.test(path) && line.startsWith("#"));
}

/** Changed lines that are neither blank nor comments (and match the focus pattern when one is given). */
export function meaningfulLines(path: string, lines: readonly string[], focus?: string): string[] {
  const focusPattern = focus ? new RegExp(focus) : undefined;
  return lines.filter((raw) => !isCommentOrBlank(path, raw) && (focusPattern ? focusPattern.test(raw.trim()) : true));
}

/** 1-based line ranges of the named declarations: a braced body, or a statement up to its semicolon. */
export function scopeRanges(path: string, text: string, names: readonly string[]): Array<readonly [number, number]> {
  const rust = path.endsWith(".rs");
  const ranges: Array<readonly [number, number]> = [];
  for (const name of names) {
    const escaped = name.replace(/[$]/g, "\\$&");
    const decl = new RegExp(
      "\\b(?:function\\*?|fn|func(?:\\s*\\([^)]*\\))?|const|let|var|static|struct|enum|class|interface|type|impl\\b[^{;\\n]*?\\bfor)\\s+" + escaped + "(?![\\w$])",
      "g",
    );
    for (const m of text.matchAll(decl)) {
      const from = m.index ?? 0;
      let parens = 0;
      let end = -1;
      for (let i = from; i < text.length; ) {
        const c = text[i] ?? "";
        if (c === '"' || c === "'" || c === "`") {
          i = skipQuoted(text, i, rust);
          continue;
        }
        if (c === "(" || c === "[") parens++;
        else if (c === ")" || c === "]") parens--;
        else if (parens === 0 && c === ";") {
          end = i;
          break;
        } else if (parens === 0 && c === "{") {
        // A brace after ':', '|', '&', '<' or ',' opens a type (an object-literal return type), not the body.
        const before = text.slice(from, i).trimEnd().slice(-1);
        if (":|&<,".includes(before) && before !== "") {
          i = matchBrace(text, i, rust);
          if (i < 0) break;
          continue;
        }
          end = matchBrace(text, i, rust) - 1;
          break;
        }
        i++;
      }
      if (end >= from) ranges.push([lineOf(text, from), lineOf(text, end)]);
    }
  }
  return ranges;
}

/** A folder member covers its production files; a file member is named on purpose (a golden vector, say) and always counts. */
function memberMatches(member: PairedMember, path: string): boolean {
  return member.paths.some((p) => (p.endsWith("/") ? path.startsWith(p) && !TEST_PATH.test(path) && !path.endsWith(".md") : path === p));
}

/**
 * Whether a changed file counts for a member: a meaningful line that matches its focus or falls in one of its scopes
 * (an added line measured on the new version, a removed one on the base, so deleting or renaming a rule counts).
 */
function memberChanged(
  member: PairedMember,
  file: ChangedFile,
  read: (path: string) => string | undefined,
  readBase: (path: string) => string | undefined,
): boolean {
  const focusPattern = member.focus ? new RegExp(member.focus) : undefined;
  const scopes = member.scopes ?? [];
  const ranges = (text: string | undefined) => (text === undefined ? undefined : scopeRanges(file.path, text, scopes));
  const after = scopes.length > 0 ? ranges(read(file.path)) : [];
  const before = scopes.length > 0 ? ranges(readBase(file.basePath ?? file.path)) : [];
  return file.lines.some((raw, index) => {
    if (isCommentOrBlank(file.path, raw)) return false;
    if (!focusPattern && scopes.length === 0) return true;
    if (focusPattern?.test(raw.trim())) return true;
    if (scopes.length === 0) return false;
    const at = file.positions?.[index];
    const known = file.removed?.[index] ? before : after;
    // Without the version to measure on (or a position), count the line: unsure means changed.
    if (known === undefined || at === undefined) return true;
    return known.some(([from, to]) => at >= from && at <= to);
  });
}

const WAIVER = /Parity-Waiver:[ \t]*([\w*-]+)[ \t]*:[ \t]*(\S[^\n]{9,})/g;

/** Domain id (or *) to reason, from commit messages, the PR description and added lines. */
export function findWaivers(texts: readonly string[]): Map<string, string> {
  const waivers = new Map<string, string>();
  for (const text of texts) for (const m of text.matchAll(WAIVER)) waivers.set(m[1] ?? "", (m[2] ?? "").trim());
  return waivers;
}

/**
 * A domain starts when one of its members changes meaningfully; it is satisfied when a member of another surface (the
 * shared core, a golden vector, another runtime) changes in the same diff, or a waiver names it.
 */
export function checkPairedDiff(
  domains: readonly PairedDomain[],
  changed: readonly ChangedFile[],
  waivers: ReadonlyMap<string, string>,
  read: (path: string) => string | undefined = () => undefined,
  readBase: (path: string) => string | undefined = () => undefined,
): GateResult {
  const findings: Finding[] = [];
  const notes: string[] = [];
  for (const domain of domains) {
    const touched: Array<{ readonly member: PairedMember; readonly files: string[] }> = [];
    for (const member of domain.members) {
      const files = changed.filter((f) => memberMatches(member, f.path) && memberChanged(member, f, read, readBase)).map((f) => f.path);
      if (files.length > 0) touched.push({ member, files });
    }
    const surfaces = new Set(touched.map((t) => t.member.surface));
    const lonely = touched.filter((t) => t.member.trigger !== false && ![...surfaces].some((s) => s !== t.member.surface));
    if (lonely.length === 0) continue;
    const waiver = waivers.get(domain.id) ?? waivers.get("*");
    if (waiver) {
      notes.push("paired-diff: " + domain.id + " waived: " + waiver);
      continue;
    }
    const changedSurface = lonely[0]?.member.surface ?? "";
    const others = domain.members.filter((m) => m.surface !== changedSurface);
    findings.push({
      gate: "paired-diff",
      where: lonely.flatMap((t) => t.files).join(", "),
      message:
        domain.id + " (" + domain.description + "): only the " + changedSurface + " side changed. Update a counterpart in the same change: " +
        others.map((m) => m.surface + " " + m.paths.join(" ")).join("; ") + ". Checklist: " + domain.checklist.join(" ") +
        " If the other surfaces need nothing, add a line 'Parity-Waiver: " + domain.id + ": <reason>' to a commit message or the PR description.",
    });
  }
  return { findings, notes };
}

// ---------- 4. Golden fixtures ----------

export interface GoldenSet {
  readonly consumers: Readonly<Record<string, readonly string[]>>;
  /** Copies elsewhere in the repository: "identical" or "variant: <reason>". */
  readonly copies?: Readonly<Record<string, string>>;
}

export interface GoldenManifest {
  readonly dirs: readonly string[];
  readonly sets: Readonly<Record<string, GoldenSet>>;
}

export const GOLDEN_SCHEMA = "goat2-golden/1";

export function checkGolden(manifest: GoldenManifest, present: readonly string[], read: (path: string) => string | undefined): Finding[] {
  const findings: Finding[] = [];
  const where = "scripts/surface-parity.json";
  for (const file of present) {
    if (!(file in manifest.sets)) findings.push({ gate: "golden", where: file, message: "unregistered vector file: list it under golden.sets with every runtime test that reads it" });
  }
  for (const [file, set] of Object.entries(manifest.sets)) {
    const text = read(file);
    if (text === undefined) {
      findings.push({ gate: "golden", where, message: file + " is registered but missing" });
      continue;
    }
    const base = file.slice(file.lastIndexOf("/") + 1);
    const runtimes = Object.keys(set.consumers);
    if (runtimes.length === 0) findings.push({ gate: "golden", where, message: file + " has no consumer" });
    for (const [runtime, consumers] of Object.entries(set.consumers)) {
      for (const consumer of consumers) {
        const consumerText = read(consumer);
        if (consumerText === undefined) findings.push({ gate: "golden", where: consumer, message: runtime + " consumer of " + file + " is missing" });
        else if (!consumerText.includes(base)) findings.push({ gate: "golden", where: consumer, message: "no longer reads " + base + " (" + runtime + " consumer of " + file + ")" });
      }
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (error) {
      findings.push({ gate: "golden", where: file, message: "is not JSON: " + (error instanceof Error ? error.message : String(error)) });
      continue;
    }
    const golden = (parsed ?? {}) as { readonly schema?: unknown; readonly domain?: unknown; readonly vectors?: unknown };
    if (golden.schema === GOLDEN_SCHEMA) {
      const stem = base.replace(/\.json$/, "");
      if (golden.domain !== stem) findings.push({ gate: "golden", where: file, message: "domain must equal the file name (" + stem + ")" });
      if (runtimes.length < 2) findings.push({ gate: "golden", where, message: file + " is a cross-runtime fixture: it needs consumers in at least two runtimes" });
      const vectors: unknown[] = Array.isArray(golden.vectors) ? golden.vectors : [];
      if (vectors.length === 0) findings.push({ gate: "golden", where: file, message: "has no vectors" });
      const names = new Set<string>();
      for (const [i, vector] of vectors.entries()) {
        const name = vector !== null && typeof vector === "object" ? (vector as { readonly name?: unknown }).name : undefined;
        if (typeof name !== "string" || name.trim().length === 0) findings.push({ gate: "golden", where: file, message: "vector " + i + " has no name" });
        else if (names.has(name)) findings.push({ gate: "golden", where: file, message: "two vectors are named " + JSON.stringify(name) });
        else names.add(name);
      }
    }
    for (const [copy, rule] of Object.entries(set.copies ?? {})) {
      const copyText = read(copy);
      if (copyText === undefined) findings.push({ gate: "golden", where, message: "copy " + copy + " of " + file + " is missing" });
      else if (rule === "identical") {
        if (copyText !== text) findings.push({ gate: "golden", where: copy, message: "differs from " + file + ": update both in the same change, or record why they differ as variant: <reason>" });
      } else if (!/^variant:\s*\S.{9,}$/.test(rule)) {
        findings.push({ gate: "golden", where, message: "copy rule for " + copy + " must be identical or variant: <reason>" });
      }
    }
  }
  return findings;
}

// ---------- 5. Exhaustive switches ----------

export interface ExhaustiveSite {
  readonly file: string;
  readonly union: string;
}

export interface ExhaustiveManifest {
  readonly roots: readonly string[];
  readonly sites: readonly ExhaustiveSite[];
}

/** A marker is a comment line of its own, directly above the switch it guards. */
const MARKER = /^[ \t]*\/\/[ \t]*parity:exhaustive[ \t]+(\S+)[ \t]*$/gm;
const HELPER = /\b(?:assertNever|exhaustiveDefault)\s*\(/;
const QUOTES = "\"'`";

/** Index after the block that opens at text[open] ("{"), skipping strings, template text and comments. */
export function matchBrace(text: string, open: number, rust = false): number {
  let depth = 0;
  for (let i = open; i < text.length; ) {
    const c = text[i] ?? "";
    const next = text[i + 1];
    if (c === "/" && next === "/") {
      const end = text.indexOf("\n", i);
      i = end < 0 ? text.length : end;
    } else if (c === "/" && next === "*") {
      const end = text.indexOf("*/", i + 2);
      i = end < 0 ? text.length : end + 2;
    } else if (QUOTES.includes(c)) {
      i = skipQuoted(text, i, rust);
    } else {
      if (c === "{") depth++;
      else if (c === "}" && --depth === 0) return i + 1;
      i++;
    }
  }
  return -1;
}

/** Top-level clauses of a switch body: each case or default label with its statements. */
function switchClauses(body: string): Array<{ readonly label: "case" | "default"; text: string }> {
  const clauses: Array<{ readonly label: "case" | "default"; text: string }> = [];
  let depth = 0;
  let current: { readonly label: "case" | "default"; text: string } | undefined;
  for (let i = 0; i < body.length; ) {
    const c = body[i] ?? "";
    if (depth === 0 && /[\s;{}:]/.test(body[i - 1] ?? " ")) {
      const label = /^(?:case\b|default\s*:)/.exec(body.slice(i, i + 12));
      if (label) {
        current = { label: label[0].startsWith("default") ? "default" : "case", text: "" };
        clauses.push(current);
      }
    }
    let next = i + 1;
    if (QUOTES.includes(c)) next = skipQuoted(body, i);
    else if (c === "/" && body[i + 1] === "/") next = body.indexOf("\n", i) < 0 ? body.length : body.indexOf("\n", i);
    else if (c === "/" && body[i + 1] === "*") next = body.indexOf("*/", i + 2) < 0 ? body.length : body.indexOf("*/", i + 2) + 2;
    else if (c === "{" || c === "(" || c === "[") depth++;
    else if (c === "}" || c === ")" || c === "]") depth--;
    if (current) current.text += body.slice(i, next);
    i = next;
  }
  return clauses;
}

export interface MarkerReport {
  readonly union: string;
  readonly line: number;
  readonly problem?: string;
}

export function exhaustiveMarkers(text: string): MarkerReport[] {
  const reports: MarkerReport[] = [];
  for (const m of text.matchAll(MARKER)) {
    const union = m[1] ?? "";
    const at = (m.index ?? 0) + m[0].length;
    const line = lineOf(text, m.index ?? 0);
    const head = /^[^\n]*\n\s*switch\s*\(/.exec(text.slice(at));
    if (!head) {
      reports.push({ union, line, problem: "the marker must sit on the line above a switch" });
      continue;
    }
    const open = text.indexOf("{", at + head[0].length);
    const close = open < 0 ? -1 : matchBrace(text, open);
    if (close < 0) {
      reports.push({ union, line, problem: "the switch body does not close" });
      continue;
    }
    const defaults = switchClauses(text.slice(open + 1, close - 1)).filter((c) => c.label === "default");
    if (defaults.length === 0) reports.push({ union, line, problem: "add default: return assertNever(x) or exhaustiveDefault(x, fallback) from @goat2/client" });
    else if (!defaults.every((d) => HELPER.test(d.text))) {
      reports.push({ union, line, problem: "the default branch swallows new variants: call assertNever(x) or exhaustiveDefault(x, fallback) from @goat2/client there" });
    } else reports.push({ union, line });
  }
  return reports;
}

export function checkExhaustive(manifest: ExhaustiveManifest, files: readonly SourceFile[]): Finding[] {
  const findings: Finding[] = [];
  const markersByFile = new Map<string, MarkerReport[]>();
  for (const file of files) {
    if (!isProductionSource(file.path)) continue;
    const reports = exhaustiveMarkers(file.text);
    if (reports.length > 0) markersByFile.set(file.path, reports);
    for (const report of reports) {
      if (report.problem) findings.push({ gate: "exhaustive", where: file.path + ":" + report.line, message: report.union + ": " + report.problem });
    }
  }
  for (const site of manifest.sites) {
    if (!(markersByFile.get(site.file) ?? []).some((r) => r.union === site.union)) {
      findings.push({
        gate: "exhaustive",
        where: site.file,
        message: "lost its '// parity:exhaustive " + site.union + "' switch: keep the exhaustive switch, or move the site in scripts/surface-parity.json",
      });
    }
  }
  return findings;
}
