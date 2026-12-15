// P5-16 slice 1: one source for the MCP catalog's derived name lists, and a drift gate for the lists that stay by hand.
//
// The agent MCP catalog (crates/goat2-host-mcp-catalog/src/registry.json and src/catalog/*.json) is the single source.
// Three allowlists are generated from it, between "// @generated begin <id>" and "// @generated end <id>" markers:
//   - antigravity-tool-names: GOAT_MCP_TOOL_NAMES (every entry's name, goat_<path>, and aliases, a dotted alias as
//     goat_<alias>), crates/goat2-engine-acp/src/agents/antigravity_goat_tools.rs;
//   - claude-read-targets: GOAT_READ_ONLY_TARGETS (every spelling of each effect "read" entry: path, name, goat_<path>,
//     raw aliases), crates/goat2-engine-claude/src/items.rs;
//   - pi-read-targets: the same set as GOAT_CALL_READ_TARGETS, crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts.
// Each list also keeps GOAT 1's frozen names (V1_LEGACY_SPELLINGS). A frozen name that the catalog starts to define is
// removed from that file (the check says so); a name the catalog drops is never moved there automatically.
// Two hand-kept lists are checked, not generated: catalog.rs SOURCES (its order feeds the catalog fingerprint) and
// instructions_catalog_groups_tests.rs MCP_CATALOG_GROUPS (an editorial grouping).
// MCP-D21: an entry's inputSchema has a host property exactly when it is hostRoutable (host sends the call to that
// machine), apart from the entries in HOST_ARGUMENTS, whose host names something else (an SSH alias, a forge, a
// machine the call acts on); GOAT 1 kept the same rule (agentSurface/hosts.ts). A hostRoutable entry reconciles on a
// hostRoutable path. The router side (a path without host refuses one) is goat2-host-mcp tests/host_parity.rs.
// Run by scripts/mcp-catalog-codegen.ts (--check, --write), the Repo Hygiene CI job and pnpm check:ratchets.

export const CATALOG_SRC = "crates/goat2-host-mcp-catalog/src";
export const REGISTRY_JSON = CATALOG_SRC + "/registry.json";
export const CATALOG_DIR = CATALOG_SRC + "/catalog";
export const CATALOG_RS = CATALOG_SRC + "/catalog.rs";
export const V1_LEGACY_SPELLINGS = "crates/goat2-host-mcp-catalog/codegen/v1-legacy-spellings.json";
export const HOST_ARGUMENTS = "crates/goat2-host-mcp-catalog/codegen/host-arguments.json";
export const INSTRUCTIONS_RS = "crates/goat2-host-core/src/core/instructions_catalog_groups_tests.rs";
export const WRITE_COMMAND = "node scripts/mcp-catalog-codegen.ts --write";

export type ListId = "toolNames" | "readTargets";

export interface GeneratedTarget {
  readonly id: string;
  readonly file: string;
  readonly list: ListId;
  readonly format: "rust-array" | "pi-set";
}

export const GENERATED_TARGETS: readonly GeneratedTarget[] = [
  { id: "antigravity-tool-names", file: "crates/goat2-engine-acp/src/agents/antigravity_goat_tools.rs", list: "toolNames", format: "rust-array" },
  { id: "claude-read-targets", file: "crates/goat2-engine-claude/src/items.rs", list: "readTargets", format: "rust-array" },
  { id: "pi-read-targets", file: "crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts", list: "readTargets", format: "pi-set" },
];

/** Spellings that call other tools or act on screens; never auto-approved as reads whatever the inputs say. */
export const NEVER_READ = ["goat_call", "surface.call", "goat_screen_run", "screen.run", "goat_run", "code.run"];

const SPELLING = /^[a-z0-9][a-z0-9_.]*$/;
const EFFECTS = new Set(["read", "write", "destructive"]);
const PI_PREFIX = "const GOAT_CALL_READ_TARGETS = new Set(";

/** Every file the generator reads, by repository-relative path (catalog/*.json included). */
export type Tree = ReadonlyMap<string, string>;

export interface CodegenResult {
  /** One line per problem; empty when everything is in sync. */
  readonly problems: readonly string[];
  /** Files whose generated regions changed (only filled by write mode, and only when every input is valid). */
  readonly writes: ReadonlyMap<string, string>;
}

interface Entry {
  readonly source: string;
  readonly path: string;
  readonly name: string;
  readonly effect: string;
  readonly aliases: readonly string[];
  /** hostRoutable: true (host sends the call to that machine). */
  readonly hostRoutable: boolean;
  /** The inputSchema has a host property. */
  readonly takesHost: boolean;
  readonly reconcile: string | undefined;
}

const goatPath = (path: string): string => "goat_" + path.replaceAll(".", "_");

/** The file names the generator needs from disk: fixed inputs plus every catalog/*.json. */
export function inputPaths(catalogFileNames: readonly string[]): string[] {
  return [
    REGISTRY_JSON,
    ...catalogFileNames.filter((f) => f.endsWith(".json")).map((f) => CATALOG_DIR + "/" + f),
    CATALOG_RS,
    V1_LEGACY_SPELLINGS,
    HOST_ARGUMENTS,
    INSTRUCTIONS_RS,
    ...GENERATED_TARGETS.map((t) => t.file),
  ];
}

function catalogSources(tree: Tree): string[] {
  const files = [...tree.keys()].filter((k) => k.startsWith(CATALOG_DIR + "/") && k.endsWith(".json")).sort();
  return [REGISTRY_JSON, ...files];
}

function loadEntries(tree: Tree, problems: string[]): Entry[] {
  const entries: Entry[] = [];
  for (const file of catalogSources(tree)) {
    const text = tree.get(file);
    if (text === undefined) {
      problems.push(file + ": missing");
      continue;
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (error) {
      problems.push(file + ": invalid JSON (" + (error as Error).message + ")");
      continue;
    }
    if (!Array.isArray(parsed)) {
      problems.push(file + ": must be a JSON array of entries");
      continue;
    }
    parsed.forEach((raw: unknown, index) => {
      const at = file + "[" + index + "]";
      if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
        problems.push(at + ": entry must be an object");
        return;
      }
      const record = raw as Record<string, unknown>;
      const strings: Record<string, string> = {};
      for (const key of ["path", "name", "effect"]) {
        const value = record[key];
        if (typeof value !== "string" || value.trim() === "") problems.push(at + ": " + key + " must be a nonempty string");
        else strings[key] = value;
      }
      const label = strings.path ?? at;
      if (strings.effect !== undefined && !EFFECTS.has(strings.effect)) {
        problems.push(label + ": effect must be read, write or destructive, got " + JSON.stringify(strings.effect));
      }
      const aliases: string[] = [];
      if (record.aliases !== undefined) {
        if (!Array.isArray(record.aliases)) problems.push(label + ": aliases must be an array of strings");
        else
          for (const alias of record.aliases) {
            if (typeof alias === "string" && alias !== "") aliases.push(alias);
            else problems.push(label + ": alias " + JSON.stringify(alias) + " must be a nonempty string");
          }
      }
      if (strings.path === undefined || strings.name === undefined || strings.effect === undefined) return;
      for (const spelling of [strings.path, strings.name, ...aliases]) {
        if (!SPELLING.test(spelling)) problems.push(label + ": spelling " + JSON.stringify(spelling) + " must match " + SPELLING.source);
      }
      if (record.hostRoutable !== undefined && typeof record.hostRoutable !== "boolean") {
        problems.push(label + ": hostRoutable must be true or false");
      }
      const schema = record.inputSchema as { properties?: Record<string, unknown> } | undefined;
      const takesHost = typeof schema?.properties === "object" && schema.properties !== null && Object.hasOwn(schema.properties, "host");
      const reconcile = typeof record.reconcile === "string" ? record.reconcile : undefined;
      entries.push({ source: file, path: strings.path, name: strings.name, effect: strings.effect, aliases, hostRoutable: record.hostRoutable === true, takesHost, reconcile });
    });
  }
  return entries;
}

/** MCP-D21: host in an entry's inputSchema matches hostRoutable, or HOST_ARGUMENTS says what host names there. */
export function checkHostRouting(tree: Tree, entries: readonly Entry[], problems: string[]): void {
  const text = tree.get(HOST_ARGUMENTS);
  if (text === undefined) {
    problems.push(HOST_ARGUMENTS + ": missing");
    return;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (error) {
    problems.push(HOST_ARGUMENTS + ": invalid JSON (" + (error as Error).message + ")");
    return;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    problems.push(HOST_ARGUMENTS + ": must be an object of catalog path to what its host argument names");
    return;
  }
  const listed = parsed as Record<string, unknown>;
  const byPath = new Map(entries.map((e) => [e.path, e]));
  for (const [path, meaning] of Object.entries(listed)) {
    if (typeof meaning !== "string" || meaning.trim() === "") problems.push(HOST_ARGUMENTS + ": " + path + " must say what its host names (a nonempty string)");
    const entry = byPath.get(path);
    if (entry === undefined) problems.push(HOST_ARGUMENTS + ": " + path + " is not a catalog path; remove it");
    else if (!entry.takesHost) problems.push(HOST_ARGUMENTS + ": " + path + " has no host in its inputSchema; remove it");
    else if (entry.hostRoutable) problems.push(HOST_ARGUMENTS + ": " + path + " is hostRoutable, so its host routes the call; remove it from the list or set hostRoutable false");
  }
  for (const e of entries) {
    if (e.hostRoutable && !e.takesHost) {
      problems.push(e.path + " (" + e.source + "): hostRoutable but its inputSchema has no host property; add host or set hostRoutable false");
    }
    if (e.takesHost && !e.hostRoutable && !Object.hasOwn(listed, e.path)) {
      problems.push(
        e.path + " (" + e.source + "): takes host but is not hostRoutable; set hostRoutable true when host sends the call to that machine, or list it in " + HOST_ARGUMENTS + " with what host names there",
      );
    }
    if (e.reconcile !== undefined) {
      const target = byPath.get(e.reconcile);
      if (target === undefined) problems.push(e.path + " (" + e.source + "): reconcile " + e.reconcile + " is not a catalog path");
      else if (e.hostRoutable && !target.hostRoutable) problems.push(e.path + " (" + e.source + "): hostRoutable, but its reconcile " + e.reconcile + " is not");
    }
  }
}

/** Every spelling an entry answers to: the loader's keys plus the Antigravity form of dotted aliases. */
function spellingsOf(entry: Entry): Set<string> {
  return new Set([entry.path, entry.name, goatPath(entry.path), ...entry.aliases, ...entry.aliases.filter((a) => a.includes(".")).map(goatPath)]);
}

/** The catalog-derived lists, as the Rust parity test (registry_contract.rs engine_allowlists_match_live_mcp_catalog_parity) spells them. */
export function deriveLists(entries: readonly { path: string; name: string; effect: string; aliases: readonly string[] }[]): {
  toolNames: Set<string>;
  readTargets: Set<string>;
  mutating: Set<string>;
} {
  const toolNames = new Set<string>();
  const readTargets = new Set<string>();
  const mutating = new Set<string>();
  for (const e of entries) {
    for (const n of [e.name, goatPath(e.path), ...e.aliases.map((a) => (a.includes(".") ? goatPath(a) : a))]) toolNames.add(n);
    const raw = [e.path, e.name, goatPath(e.path), ...e.aliases];
    if (e.effect === "read") raw.forEach((s) => readTargets.add(s));
    else spellingsOf({ ...e, source: "" }).forEach((s) => mutating.add(s));
  }
  return { toolNames, readTargets, mutating };
}

function checkCollisions(entries: readonly Entry[], problems: string[]): void {
  const owner = new Map<string, Entry>();
  for (const entry of entries) {
    for (const spelling of spellingsOf(entry)) {
      const previous = owner.get(spelling);
      if (previous !== undefined && previous !== entry) {
        problems.push("spelling " + spelling + " belongs to both " + previous.path + " (" + previous.source + ") and " + entry.path + " (" + entry.source + ")");
      } else owner.set(spelling, entry);
    }
  }
}

function loadLegacy(tree: Tree, problems: string[]): Record<ListId, string[]> {
  const empty = { toolNames: [], readTargets: [] };
  const text = tree.get(V1_LEGACY_SPELLINGS);
  if (text === undefined) {
    problems.push(V1_LEGACY_SPELLINGS + ": missing");
    return empty;
  }
  let parsed: Record<string, unknown>;
  try {
    parsed = JSON.parse(text) as Record<string, unknown>;
  } catch (error) {
    problems.push(V1_LEGACY_SPELLINGS + ": invalid JSON (" + (error as Error).message + ")");
    return empty;
  }
  const out: Record<ListId, string[]> = { toolNames: [], readTargets: [] };
  for (const key of ["toolNames", "readTargets"] as const) {
    const list = parsed[key];
    if (!Array.isArray(list) || !list.every((s) => typeof s === "string" && SPELLING.test(s))) {
      problems.push(V1_LEGACY_SPELLINGS + ": " + key + " must be an array of names matching " + SPELLING.source);
      continue;
    }
    for (let i = 1; i < list.length; i++) {
      if (!(list[i - 1] < list[i])) problems.push(V1_LEGACY_SPELLINGS + ": " + key + " must be sorted without duplicates (" + list[i - 1] + ", " + list[i] + ")");
    }
    out[key] = list as string[];
  }
  return out;
}

function block(text: string, start: string, file: string, problems: string[]): string | undefined {
  const begin = text.indexOf(start);
  if (begin < 0) {
    problems.push(file + ": cannot find " + JSON.stringify(start));
    return undefined;
  }
  const end = text.indexOf("\n];", begin);
  if (end < 0) {
    problems.push(file + ": unterminated " + JSON.stringify(start));
    return undefined;
  }
  // Comments are not code: a commented-out Source or path must not count as listed.
  return text.slice(begin + start.length, end).replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
}

/** catalog.rs SOURCES: registry.json first, then every catalog/*.json exactly once, each name equal to its include_str!. */
export function checkSources(tree: Tree, problems: string[]): void {
  const text = tree.get(CATALOG_RS);
  if (text === undefined) {
    problems.push(CATALOG_RS + ": missing");
    return;
  }
  const body = block(text, "pub const SOURCES: &[Source] = &[", CATALOG_RS, problems);
  if (body === undefined) return;
  const pattern = /Source\s*\{\s*name:\s*"([^"]+)",\s*json:\s*include_str!\("([^"]+)"\),?\s*\}/g;
  const listed: string[] = [];
  for (const m of body.matchAll(pattern)) {
    const [, name = "", include = ""] = m;
    if (name !== include) problems.push(CATALOG_RS + ": SOURCES name " + name + " does not match include_str!(\"" + include + "\")");
    listed.push(include);
  }
  const declared = (body.match(/Source\s*\{/g) ?? []).length;
  if (declared !== listed.length) problems.push(CATALOG_RS + ": " + (declared - listed.length) + " SOURCES entries are not of the form Source { name: \"x\", json: include_str!(\"x\") }");
  const expected = catalogSources(tree).map((f) => f.slice(CATALOG_SRC.length + 1));
  if (listed[0] !== "registry.json") problems.push(CATALOG_RS + ": SOURCES must start with registry.json");
  const seen = new Set<string>();
  for (const s of listed) {
    if (seen.has(s)) problems.push(CATALOG_RS + ": SOURCES lists " + s + " twice");
    seen.add(s);
  }
  for (const s of expected) if (!seen.has(s)) problems.push(CATALOG_RS + ": SOURCES is missing " + s + " (add a Source for it; its tools are not loaded)");
  for (const s of seen) if (!expected.includes(s)) problems.push(CATALOG_RS + ": SOURCES lists " + s + ", which is not a catalog file");
}

/** instructions_catalog_groups_tests.rs MCP_CATALOG_GROUPS: every catalog path exactly once, nothing else. */
export function checkGroups(tree: Tree, paths: ReadonlySet<string>, problems: string[]): void {
  const text = tree.get(INSTRUCTIONS_RS);
  if (text === undefined) {
    problems.push(INSTRUCTIONS_RS + ": missing");
    return;
  }
  const body = block(text, "const MCP_CATALOG_GROUPS: &[CatalogGroup] = &[", INSTRUCTIONS_RS, problems);
  if (body === undefined) return;
  const grouped: string[] = [];
  for (const m of body.matchAll(/paths:\s*&\[([^\]]*)\]/g)) for (const s of (m[1] ?? "").matchAll(/"([^"]+)"/g)) grouped.push(s[1] ?? "");
  const seen = new Set<string>();
  for (const p of grouped) {
    if (seen.has(p)) problems.push(INSTRUCTIONS_RS + ": MCP_CATALOG_GROUPS lists " + p + " twice");
    seen.add(p);
  }
  for (const p of [...paths].sort()) if (!seen.has(p)) problems.push(INSTRUCTIONS_RS + ": MCP_CATALOG_GROUPS is missing catalog path " + p + " (add it to a group)");
  for (const p of [...seen].sort()) if (!paths.has(p)) problems.push(INSTRUCTIONS_RS + ": MCP_CATALOG_GROUPS lists " + p + ", which is not a catalog path");
}

const beginMarker = (id: string): RegExp => new RegExp("^[ \\t]*// @generated begin " + id + "(?::.*)?$", "gm");
const endMarker = (id: string): RegExp => new RegExp("^[ \\t]*// @generated end " + id + "[ \\t]*$", "gm");

/** The lines between a target's begin and end markers, as [start, end) offsets. */
function region(text: string, target: GeneratedTarget, problems: string[]): [number, number] | undefined {
  if (text.includes("\r")) {
    problems.push(target.file + ": has CR line endings; the generator reads and writes LF only");
    return undefined;
  }
  const begins = [...text.matchAll(beginMarker(target.id))];
  const ends = [...text.matchAll(endMarker(target.id))];
  const [begin] = begins;
  const [end] = ends;
  if (begins.length !== 1 || ends.length !== 1 || begin === undefined || end === undefined) {
    problems.push(target.file + ": needs exactly one \"// @generated begin " + target.id + "\" and one \"// @generated end " + target.id + "\" line (found " + begins.length + " and " + ends.length + ")");
    return undefined;
  }
  const start = begin.index + begin[0].length + 1;
  if (end.index < start) {
    problems.push(target.file + ": the end marker of " + target.id + " comes before its begin marker");
    return undefined;
  }
  const before = text.slice(0, begin.index);
  const after = text.slice(end.index + end[0].length);
  if (target.format === "rust-array" && (!before.endsWith("= &[\n") || !after.startsWith("\n];"))) {
    problems.push(target.file + ": the " + target.id + " markers must enclose the whole array (begin right after \"= &[\", end right before \"];\")");
    return undefined;
  }
  if (target.format === "pi-set" && (before.includes(PI_PREFIX) || after.includes(PI_PREFIX))) {
    problems.push(target.file + ": GOAT_CALL_READ_TARGETS is declared outside its " + target.id + " markers");
    return undefined;
  }
  return [start, end.index];
}

export function render(target: GeneratedTarget, names: readonly string[]): string {
  if (target.format === "pi-set") return PI_PREFIX + JSON.stringify(names) + ");\n";
  return names.map((n) => '    "' + n + '",\n').join("");
}

function describeDrift(current: string, names: readonly string[]): string {
  const have = new Set([...current.matchAll(/"([^"]+)"/g)].map((m) => m[1] ?? ""));
  const want = new Set(names);
  const missing = names.filter((n) => !have.has(n));
  const stale = [...have].filter((n) => !want.has(n)).sort();
  const show = (list: string[]): string => list.slice(0, 8).join(", ") + (list.length > 8 ? ", .." : "");
  const parts: string[] = [];
  if (missing.length) parts.push(missing.length + " missing: " + show(missing));
  if (stale.length) parts.push(stale.length + " stale: " + show(stale));
  return parts.length ? parts.join("; ") : "order or formatting differs";
}

/** Check (or, with write, regenerate) every generated region and check every hand-kept list. */
export function runCodegen(tree: Tree, mode: "check" | "write"): CodegenResult {
  const problems: string[] = [];
  const entries = loadEntries(tree, problems);
  const paths = new Set<string>();
  for (const e of entries) {
    if (paths.has(e.path)) problems.push("path " + e.path + " is declared twice");
    paths.add(e.path);
  }
  checkCollisions(entries, problems);
  const derived = deriveLists(entries);
  const legacy = loadLegacy(tree, problems);
  for (const n of legacy.toolNames) if (derived.toolNames.has(n)) problems.push(V1_LEGACY_SPELLINGS + ": toolNames " + n + " is now defined by the catalog; remove it from the frozen list");
  for (const n of legacy.readTargets) {
    if (derived.readTargets.has(n)) problems.push(V1_LEGACY_SPELLINGS + ": readTargets " + n + " is now defined by the catalog; remove it from the frozen list");
    if (derived.mutating.has(n)) problems.push(V1_LEGACY_SPELLINGS + ": readTargets " + n + " is a write or destructive catalog tool and must never be auto-approved as a read");
  }
  const lists: Record<ListId, string[]> = {
    toolNames: [...new Set([...derived.toolNames, ...legacy.toolNames])].sort(),
    // A frozen read name that a write now owns is reported above and never merged, so no hint asks to add it.
    readTargets: [...new Set([...derived.readTargets, ...legacy.readTargets.filter((n) => !derived.mutating.has(n))])].sort(),
  };
  for (const n of NEVER_READ) if (lists.readTargets.includes(n)) problems.push("read targets would include " + n + ", which must never be auto-approved as a read");
  checkSources(tree, problems);
  checkGroups(tree, paths, problems);
  checkHostRouting(tree, entries, problems);
  const inputProblems = problems.length;

  const drift: string[] = [];
  const writes = new Map<string, string>();
  const regionProblems: string[] = [];
  for (const target of GENERATED_TARGETS) {
    const text = writes.get(target.file) ?? tree.get(target.file);
    if (text === undefined) {
      regionProblems.push(target.file + ": missing");
      continue;
    }
    const range = region(text, target, regionProblems);
    if (range === undefined) continue;
    const current = text.slice(range[0], range[1]);
    const next = render(target, lists[target.list]);
    if (current === next) continue;
    drift.push(target.file + ": generated region " + target.id + " is out of date (" + describeDrift(current, lists[target.list]) + "); run " + WRITE_COMMAND);
    writes.set(target.file, text.slice(0, range[0]) + next + text.slice(range[1]));
  }
  problems.push(...regionProblems);
  if (mode === "write") {
    if (inputProblems > 0 || regionProblems.length > 0) {
      problems.push("--write refused: fix the problems above first (it only rewrites generated regions)");
      return { problems, writes: new Map() };
    }
    return { problems, writes };
  }
  problems.push(...drift);
  return { problems, writes: new Map() };
}
