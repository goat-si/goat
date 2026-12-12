// P15-10 feature index codegen: apps/web/src/slot-features/<name>/manifest.ts -> apps/web/src/feature-slots/featureIndex.gen.ts.
// A manifest is read with the TypeScript compiler API and never run: it may hold `import type` statements and one
// `export const manifest = { ... }` of literals whose `load` is `() => import("./<file>")` inside its own folder. The
// generated index copies the data as literals and keeps that one import(), so the bundler splits every feature into its own
// chunk, a manifest is never bundled, and nothing about features is discovered at runtime.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { SLOT_IDS, isSlotId, slotTable, validateFeatureManifest, type SlotId } from "../../packages/goat2-features/src/index.ts";

export const WEB_SRC = "apps/web/src";
export const WEB_FEATURES_DIR = WEB_SRC + "/slot-features";
export const FEATURE_INDEX_FILE = WEB_SRC + "/feature-slots/featureIndex.gen.ts";
export const WIRE_BUDGETS_FILE = "scripts/metrics/wire/budgets.json";
/** Folders whose slot hosts do not count as the shell hosting a slot (the slot host itself, the SDK, the features). */
const NOT_SHELL = [WEB_FEATURES_DIR + "/", WEB_SRC + "/feature-slots/", WEB_SRC + "/feature-sdk/"];
const TEST_OR_GENERATED = /(?:\.(?:test|spec)\.[cm]?[jt]sx?$)|(?:(?:^|\/)(?:test|tests|__tests__|test-fixtures)\/)|(?:\.gen\.[cm]?[jt]sx?$)/;
const ENTRY_SPEC = /^\.\/(?:[A-Za-z0-9_-]+\/)*[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.(?:tsx|ts)$/;

export type ManifestLiteral = string | number | boolean | readonly ManifestLiteral[] | { readonly [key: string]: ManifestLiteral };

export interface ParsedManifest {
  /** The manifest's data without load. */
  readonly data: { readonly [key: string]: ManifestLiteral };
  /** load's import() target, relative to the feature folder ("./feature.tsx"). */
  readonly entry: string;
}

export interface FeatureEntry extends ParsedManifest {
  readonly folder: string;
  readonly id: string;
  /** Repo-relative path of the feature's entry module. */
  readonly entryPath: string;
}

export interface CollectResult {
  readonly features: readonly FeatureEntry[];
  readonly hostedSlots: readonly SlotId[];
  readonly problems: readonly string[];
}

function unwrap(node: ts.Expression): ts.Expression {
  let at = node;
  while (ts.isSatisfiesExpression(at) || ts.isAsExpression(at) || ts.isParenthesizedExpression(at)) at = at.expression;
  return at;
}

function propertyName(name: ts.PropertyName): string | null {
  return ts.isIdentifier(name) || ts.isStringLiteral(name) ? name.text : null;
}

/** The literal a manifest value spells, or a problem. */
function literalOf(node: ts.Expression, where: string, problems: string[]): ManifestLiteral | undefined {
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return node.text;
  if (ts.isNumericLiteral(node)) return Number(node.text);
  if (ts.isPrefixUnaryExpression(node) && node.operator === ts.SyntaxKind.MinusToken && ts.isNumericLiteral(node.operand)) return -Number(node.operand.text);
  if (node.kind === ts.SyntaxKind.TrueKeyword) return true;
  if (node.kind === ts.SyntaxKind.FalseKeyword) return false;
  if (ts.isArrayLiteralExpression(node)) {
    const out: ManifestLiteral[] = [];
    for (const [index, element] of node.elements.entries()) {
      const value = ts.isSpreadElement(element) ? undefined : literalOf(element, where + "[" + index + "]", problems);
      if (ts.isSpreadElement(element)) problems.push(where + ": a spread is not a literal");
      if (value !== undefined) out.push(value);
    }
    return out;
  }
  if (ts.isObjectLiteralExpression(node)) {
    const out: Record<string, ManifestLiteral> = {};
    for (const property of node.properties) {
      const name = ts.isPropertyAssignment(property) ? propertyName(property.name) : null;
      if (!ts.isPropertyAssignment(property) || name === null) {
        problems.push(where + ": only plain \"key: value\" properties are allowed");
        continue;
      }
      const value = literalOf(property.initializer, where + "." + name, problems);
      if (value !== undefined) out[name] = value;
    }
    return out;
  }
  problems.push(where + ": " + node.getText() + " is not a literal");
  return undefined;
}

/** load: () => import("./<file>"), and nothing else. */
function entryOf(node: ts.Expression, problems: string[]): string | null {
  const fail = () => {
    problems.push("load must be () => import(\"./<file>.tsx\") naming a file in the feature's folder");
    return null;
  };
  if (!ts.isArrowFunction(node) || node.parameters.length > 0 || node.modifiers?.length) return fail();
  const body = ts.isParenthesizedExpression(node.body as ts.Expression) ? (node.body as ts.ParenthesizedExpression).expression : node.body;
  if (!ts.isCallExpression(body) || body.expression.kind !== ts.SyntaxKind.ImportKeyword || body.arguments.length !== 1) return fail();
  const spec = body.arguments[0];
  if (spec === undefined || !ts.isStringLiteral(spec) || !ENTRY_SPEC.test(spec.text)) return fail();
  return spec.text;
}

/** Reads one manifest.ts without running it. */
export function parseManifest(file: string, text: string): { readonly manifest: ParsedManifest | null; readonly problems: string[] } {
  const problems: string[] = [];
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  let found: ts.ObjectLiteralExpression | null = null;
  for (const statement of source.statements) {
    if (ts.isImportDeclaration(statement)) {
      if (!statement.importClause?.isTypeOnly) problems.push("only \"import type\" statements are allowed (a manifest runs no code)");
      continue;
    }
    const exported = ts.isVariableStatement(statement) && statement.modifiers?.some((m) => m.kind === ts.SyntaxKind.ExportKeyword);
    const declaration = exported && statement.declarationList.flags & ts.NodeFlags.Const ? statement.declarationList.declarations : null;
    const only = declaration?.length === 1 ? declaration[0] : undefined;
    if (only && ts.isIdentifier(only.name) && only.name.text === "manifest" && only.initializer && found === null) {
      const object = unwrap(only.initializer);
      if (ts.isObjectLiteralExpression(object)) {
        found = object;
        continue;
      }
    }
    problems.push("unexpected statement: " + statement.getText().split("\n")[0]);
  }
  if (found === null) {
    problems.push("no \"export const manifest = { ... }\" object");
    return { manifest: null, problems };
  }
  const data: Record<string, ManifestLiteral> = {};
  let entry: string | null = null;
  for (const property of found.properties) {
    const name = ts.isPropertyAssignment(property) ? propertyName(property.name) : null;
    if (!ts.isPropertyAssignment(property) || name === null) {
      problems.push("manifest: only plain \"key: value\" properties are allowed");
      continue;
    }
    if (name === "load") {
      entry = entryOf(property.initializer, problems);
      continue;
    }
    const value = literalOf(property.initializer, name, problems);
    if (value !== undefined) data[name] = value;
  }
  if (entry === null && !problems.some((p) => p.startsWith("load"))) problems.push("load is missing");
  return { manifest: problems.length === 0 && entry !== null ? { data, entry } : null, problems };
}

function walk(root: string, dir: string, out: string[]): void {
  let names: NodeFS.Dirent[];
  try {
    names = NodeFS.readdirSync(NodePath.join(root, dir), { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of names) {
    if (entry.name === "node_modules" || entry.name === "dist") continue;
    const rel = dir + "/" + entry.name;
    if (entry.isDirectory()) walk(root, rel, out);
    else if (/\.[cm]?[jt]sx?$/.test(entry.name)) out.push(rel);
  }
}

/** The slots shell files host: the literal slot of every <FeatureSlot> outside the features, the SDK and the slot host. */
export function hostedSlots(root: string, problems: string[] = []): SlotId[] {
  const files: string[] = [];
  walk(root, WEB_SRC, files);
  const out = new Set<SlotId>();
  for (const file of files.sort()) {
    if (NOT_SHELL.some((prefix) => file.startsWith(prefix)) || TEST_OR_GENERATED.test(file)) continue;
    const text = NodeFS.readFileSync(NodePath.join(root, file), "utf8");
    if (!text.includes("<FeatureSlot")) continue;
    const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
    const visit = (node: ts.Node) => {
      if ((ts.isJsxSelfClosingElement(node) || ts.isJsxOpeningElement(node)) && node.tagName.getText() === "FeatureSlot") {
        const slot = node.attributes.properties.find((a) => ts.isJsxAttribute(a) && a.name.getText() === "slot");
        const value = slot && ts.isJsxAttribute(slot) && slot.initializer && ts.isStringLiteral(slot.initializer) ? slot.initializer.text : null;
        if (value !== null && isSlotId(value)) out.add(value);
        else problems.push(file + ": <FeatureSlot> needs a literal slot id (slot=\"thread.stage\")");
      }
      ts.forEachChild(node, visit);
    };
    visit(source);
  }
  return SLOT_IDS.filter((slot) => out.has(slot));
}

function wireScenarioNames(root: string): Set<string> {
  const doc = JSON.parse(NodeFS.readFileSync(NodePath.join(root, WIRE_BUDGETS_FILE), "utf8")) as { scenarios?: { name?: string }[] };
  return new Set((doc.scenarios ?? []).map((s) => s.name ?? "").filter(Boolean));
}

/** Every feature folder's manifest, checked, with the slots the shell hosts. */
export function collectFeatures(root: string): CollectResult {
  const problems: string[] = [];
  const hosted = hostedSlots(root, problems);
  const features: FeatureEntry[] = [];
  let entries: NodeFS.Dirent[] = [];
  try {
    entries = NodeFS.readdirSync(NodePath.join(root, WEB_FEATURES_DIR), { withFileTypes: true });
  } catch {
    return { features, hostedSlots: hosted, problems };
  }
  let scenarios: Set<string> | null = null;
  for (const dirent of entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
    const at = WEB_FEATURES_DIR + "/" + dirent.name;
    if (!dirent.isDirectory()) {
      problems.push(at + ": only feature folders belong in " + WEB_FEATURES_DIR);
      continue;
    }
    const file = at + "/manifest.ts";
    if (!NodeFS.existsSync(NodePath.join(root, file))) {
      problems.push(at + ": no manifest.ts");
      continue;
    }
    const parsed = parseManifest(file, NodeFS.readFileSync(NodePath.join(root, file), "utf8"));
    const local = parsed.problems.map((p) => file + ": " + p);
    if (parsed.manifest !== null) {
      const { data, entry } = parsed.manifest;
      const loadable = { ...data, load: () => Promise.resolve({ default: { slots: {} } }) };
      local.push(...validateFeatureManifest(loadable, { folder: dirent.name, hostedSlots: new Set(hosted) }).map((p) => file + ": " + p));
      const entryPath = at + "/" + entry.slice(2);
      if (!NodeFS.existsSync(NodePath.join(root, entryPath))) local.push(file + ": load imports " + entry + ", which does not exist");
      const budget = data["budget"];
      const wire = budget && typeof budget === "object" && !Array.isArray(budget) ? (budget as Record<string, ManifestLiteral>)["wireScenarios"] : undefined;
      if (Array.isArray(wire)) {
        scenarios ??= wireScenarioNames(root);
        for (const name of wire) if (typeof name === "string" && !scenarios.has(name)) local.push(file + ": wire scenario " + name + " is not in " + WIRE_BUDGETS_FILE);
      }
      local.push(...idleTimerProblems(root, at));
      if (local.length === 0) features.push({ folder: dirent.name, id: String(data["id"]), data, entry, entryPath });
    }
    problems.push(...local);
  }
  return { features, hostedSlots: hosted, problems };
}

/**
 * budget.idleTimers is 0: a feature never names setInterval (a call, window.setInterval, (0, setInterval)(...) or a
 * reference passed on); lib/visibleInterval.ts is the interval that stops while the page is hidden.
 */
function idleTimerProblems(root: string, folder: string): string[] {
  const files: string[] = [];
  walk(root, folder, files);
  const out: string[] = [];
  for (const file of files.sort()) {
    if (TEST_OR_GENERATED.test(file)) continue;
    const text = NodeFS.readFileSync(NodePath.join(root, file), "utf8");
    const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
    let line = 0;
    const visit = (node: ts.Node) => {
      if (line === 0 && ts.isIdentifier(node) && node.text === "setInterval") line = source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;
      else ts.forEachChild(node, visit);
    };
    visit(source);
    if (line > 0) out.push(file + ":" + line + ": setInterval keeps a timer while the feature is idle (budget.idleTimers is 0); use lib/visibleInterval.ts");
  }
  return out;
}

const KEY_ORDER: Readonly<Record<string, readonly string[]>> = {
  "": ["id", "manifestVersion", "requires", "surfaces", "slots", "load", "budget"],
  requires: ["hostCapabilities", "contractsMin"],
  surfaces: ["desktop", "web", "mobile"],
  slot: ["slot", "order", "when"],
  budget: ["entryBytes", "chunkGzipMax", "idleTimers", "wireScenarios"],
};

function render(value: ManifestLiteral, indent: string, orderKey: string): string {
  if (typeof value === "string") return JSON.stringify(value);
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  if (Array.isArray(value)) {
    if (value.length === 0) return "[]";
    const inner = value.map((item) => render(item, indent + "  ", orderKey === "slots" ? "slot" : ""));
    const flat = "[" + inner.join(", ") + "]";
    return flat.length <= 100 ? flat : "[\n" + inner.map((item) => indent + "  " + item).join(",\n") + ",\n" + indent + "]";
  }
  const record = value as Record<string, ManifestLiteral>;
  const order = KEY_ORDER[orderKey] ?? [];
  const keys = [...order.filter((k) => k in record), ...Object.keys(record).filter((k) => !order.includes(k)).sort()];
  if (keys.length === 0) return "{}";
  return "{ " + keys.map((k) => (/^[A-Za-z_$][\w$]*$/.test(k) ? k : JSON.stringify(k)) + ": " + render(record[k] as ManifestLiteral, indent, k)).join(", ") + " }";
}

/** featureIndex.gen.ts for these features (sorted by folder). */
export function renderFeatureIndex(features: readonly FeatureEntry[], hosted: readonly SlotId[]): string {
  const table = slotTable(features.map((f) => ({ id: f.id, surfaces: {}, slots: (f.data["slots"] as unknown as { slot: SlotId }[]) ?? [] })));
  const lines = [
    "// GENERATED by scripts/generate-feature-index.ts from apps/web/src/slot-features/*/manifest.ts; do not edit. Change a manifest",
    "// and run node scripts/generate-feature-index.ts --write (pnpm check:ratchets runs --check). Each manifest is copied as",
    "// literals and keeps its one import() of the feature's entry, so every feature is its own chunk and none is in the entry.",
    "//",
    "// Hosted slots: " + (hosted.length ? hosted.join(", ") : "none"),
    ...SLOT_IDS.filter((slot) => table[slot].length > 0).map((slot) => "// " + slot + ": " + table[slot].join(", ")),
    "import type { WebFeatureManifest } from \"../feature-sdk/slots.ts\";",
    "",
    "export const FEATURE_MANIFESTS: readonly WebFeatureManifest[] = [",
  ];
  for (const feature of features) {
    lines.push("  {");
    for (const key of KEY_ORDER[""] ?? []) {
      if (key === "load") lines.push("    load: () => import(" + JSON.stringify("../slot-features/" + feature.folder + "/" + feature.entry.slice(2)) + "),");
      else if (key in feature.data) lines.push("    " + key + ": " + render(feature.data[key] as ManifestLiteral, "    ", key) + ",");
    }
    lines.push("  },");
  }
  lines.push("];", "");
  return lines.join("\n");
}
