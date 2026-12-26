// P15-10 feature boundary ratchets (docs/design/devlog/2026-12-12-p15-10-feature-manifest-slots.md). The app shell reaches
// its features only through the generated index (apps/web/src/feature-slots/featureIndex.gen.ts), which loads each
// feature's entry with import(); a feature reaches the app only through its public surfaces, listed below, and gets the
// shell's context as slot props (apps/web/src/feature-sdk/slots.ts). Read with the TypeScript AST, so type-only imports,
// re-exports, import() and import("...") types all count.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { isTestCode } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const FEATURE_RATCHET_IDS = ["core-imports-feature", "feature-imports-core-internal"] as const;

export type FeatureRatchetId = (typeof FEATURE_RATCHET_IDS)[number];

export const FEATURE_DESCRIPTIONS: Readonly<Record<FeatureRatchetId, string>> = {
  "core-imports-feature":
    "Imports of apps/web/src/slot-features/ from the rest of apps/web/src (types and import() included); only the generated feature index loads each feature's entry with import() (P15-10, scripts/lib/ratchet-features.ts)",
  "feature-imports-core-internal":
    "Imports in apps/web/src/slot-features/ beyond a feature's public surfaces (packages, its own folder, src/feature-sdk/, the kit and the shared modules scripts/lib/ratchet-features.ts lists; never src/app/, src/shell/, src/feature-slots/ or another feature), and value imports of app code in src/feature-sdk/ (P15-10)",
};

const WEB = "apps/web/src/";
export const FEATURES_PREFIX = WEB + "slot-features/";
export const FEATURE_SDK_PREFIX = WEB + "feature-sdk/";
export const FEATURE_INDEX = WEB + "feature-slots/featureIndex.gen.ts";

/** The shell's own frame: never a feature's public surface. */
export const CORE_INTERNAL_PREFIXES = [WEB + "app/", WEB + "shell/", WEB + "feature-slots/", FEATURES_PREFIX] as const;
export const CORE_INTERNAL_FILES = [WEB + "main.tsx", WEB + "App.tsx"] as const;

/** Folders a feature may import from: the SDK, the kit, and app-wide services. */
export const FEATURE_PUBLIC_PREFIXES: readonly string[] = [
  FEATURE_SDK_PREFIX,
  WEB + "lib/",
  WEB + "hooks/",
  WEB + "components/ui/",
  WEB + "components/solar/",
  WEB + "host/",
  WEB + "i18n/",
  WEB + "paper/",
  WEB + "assets/",
];

/** Single shared modules a feature may import, each also used by the shell (P15-10 audit of the three features). */
export const FEATURE_PUBLIC_FILES: readonly string[] = [
  // bot-home
  WEB + "bot-home/BotChromeChips.tsx",
  WEB + "bot-home/BotFacePicker.tsx",
  WEB + "bot-home/Face.tsx",
  WEB + "bot-home/ProactiveDraftModal.tsx",
  WEB + "bot-home/botActivity.ts",
  WEB + "bot-home/botHome.css",
  WEB + "bot-home/copy.ts",
  WEB + "bot-home/poolBrain.ts",
  WEB + "bot-home/poolCopy.ts",
  WEB + "bot-home/proactiveClient.ts",
  WEB + "bot-home/sidebarCopy.ts",
  WEB + "bot-home/taskListState.ts",
  // fleet
  WEB + "fleet/fleetControlMeta.ts",
  WEB + "fleet/fleetSnapshot.ts",
  WEB + "fleet/localMachine.ts",
  WEB + "fleet/machineState.ts",
  WEB + "fleet/useFleetFeed.ts",
  // motion
  WEB + "motion/microMotion.css",
  // media-gen
  WEB + "media-gen/HintButton.tsx",
  WEB + "media-gen/MediaLightbox.tsx",
  WEB + "media-gen/api.ts",
  WEB + "media-gen/capabilitiesStore.ts",
  WEB + "media-gen/icons.tsx",
  WEB + "media-gen/media-studio.css",
  WEB + "media-gen/studio.ts",
  WEB + "media-gen/useMediaFileSrc.ts",
  // settings
  WEB + "settings/bot/ResetBotMemoryDialog.tsx",
  WEB + "settings/botChannelHostAdapter.ts",
  WEB + "settings/routines/hostAdapter.ts",
  WEB + "settings/routines/types.ts",
  WEB + "settings/slackHostAdapter.ts",
  WEB + "settings/slackSettingsModel.ts",
  // artifacts
  WEB + "artifacts/ArtifactIcons.tsx",
  WEB + "artifacts/ArtifactQuickActions.tsx",
  WEB + "artifacts/artifactGroups.ts",
  WEB + "artifacts/navigation.ts",
  WEB + "artifacts/useArtifacts.ts",
  // (root)
  WEB + "HintTooltip.tsx",
  WEB + "confirmDialog.ts",
  WEB + "uiHelpersEntry.ts",
  // threads
  WEB + "threads/clearSessionConfirm.ts",
  // ui-state
  WEB + "ui-state/ime.ts",
  WEB + "ui-state/imeForm.ts",
  WEB + "ui-state/shortcuts.ts",
];

/** Modules a feature may take only these named exports from (the v1 surfaces barrel, the Settings path constants). */
export const FEATURE_PUBLIC_NAMES: Readonly<Record<string, readonly string[]>> = {
  [WEB + "surfaces.ts"]: ["confirmDialog", "botTaskPullRequestsSpokenLabel", "V1BotTaskPullRequestChips", "SidebarResizeHandle", "useThreadSidebarWidth"],
  [WEB + "settings/SettingsMode.tsx"]: ["SETTINGS_SECRETS_PATH"],
};

const CODE = /\.[cm]?[jt]sx?$/;
const EXTENSIONS = [".ts", ".tsx", ".js", ".jsx", ".mts", ".cts", ".mjs", ".cjs", ".css", ".json"];

interface ImportSite {
  readonly spec: string;
  readonly line: number;
  /** "static" (import/export ... from, side effect), "dynamic" (import()) or "type" (import type, import("...") types). */
  readonly kind: "static" | "dynamic" | "type";
  /** Imported names of a named import or re-export; null for default, namespace, side-effect or dynamic imports. */
  readonly names: readonly string[] | null;
  /**
   * An import() whose specifier is not a string literal: "template" (spec is the template's static text, its first part
   * resolvable) or "opaque" (any other expression; spec is its source text). Absent for a literal specifier.
   */
  readonly computed?: "template" | "opaque";
}

export function importSites(file: string, text: string): ImportSite[] {
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const out: ImportSite[] = [];
  const line = (node: ts.Node) => source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;
  const visit = (node: ts.Node) => {
    if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)) {
      const clause = node.importClause;
      const bindings = clause?.namedBindings;
      const named = bindings && ts.isNamedImports(bindings) && !clause.name ? bindings.elements.map((e) => (e.propertyName ?? e.name).text) : null;
      const typeOnly = clause?.isTypeOnly === true || (bindings !== undefined && ts.isNamedImports(bindings) && !clause?.name && bindings.elements.length > 0 && bindings.elements.every((e) => e.isTypeOnly));
      out.push({ spec: node.moduleSpecifier.text, line: line(node), kind: typeOnly ? "type" : "static", names: named });
    } else if (ts.isExportDeclaration(node) && node.moduleSpecifier && ts.isStringLiteral(node.moduleSpecifier)) {
      const named = node.exportClause && ts.isNamedExports(node.exportClause) ? node.exportClause.elements.map((e) => (e.propertyName ?? e.name).text) : null;
      out.push({ spec: node.moduleSpecifier.text, line: line(node), kind: node.isTypeOnly ? "type" : "static", names: named });
    } else if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword && node.arguments[0]) {
      const argument = node.arguments[0];
      if (ts.isStringLiteralLike(argument)) out.push({ spec: argument.text, line: line(node), kind: "dynamic", names: null });
      else if (ts.isTemplateExpression(argument)) {
        const text = argument.head.text + argument.templateSpans.map((span) => "${}" + span.literal.text).join("");
        out.push({ spec: text, line: line(node), kind: "dynamic", names: null, computed: "template" });
      } else out.push({ spec: argument.getText(source), line: line(node), kind: "dynamic", names: null, computed: "opaque" });
    } else if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument) && ts.isStringLiteral(node.argument.literal)) {
      out.push({ spec: node.argument.literal.text, line: line(node), kind: "type", names: null });
    } else if (
      ts.isCallExpression(node) &&
      ts.isPropertyAccessExpression(node.expression) &&
      ts.isMetaProperty(node.expression.expression) &&
      node.expression.expression.keywordToken === ts.SyntaxKind.ImportKeyword &&
      node.expression.name.text === "glob"
    ) {
      // import.meta.glob("./x/*.ts" | [...]): each pattern is a computed import whose head runs to its first "*".
      const first = node.arguments[0];
      const patterns = first && ts.isArrayLiteralExpression(first) ? [...first.elements] : first ? [first] : [];
      for (const pattern of patterns) {
        if (ts.isStringLiteralLike(pattern)) {
          const star = pattern.text.indexOf("*");
          const text = star === -1 ? pattern.text : pattern.text.slice(0, star) + "${}" + pattern.text.slice(star + 1);
          out.push({ spec: text, line: line(node), kind: "dynamic", names: null, computed: "template" });
        } else out.push({ spec: pattern.getText(source), line: line(node), kind: "dynamic", names: null, computed: "opaque" });
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return out;
}

function exists(root: string, file: string): boolean {
  try {
    return NodeFS.statSync(NodePath.join(root, file)).isFile();
  } catch {
    return false;
  }
}

/** The repo file a relative or ~/ specifier names, null for a package, undefined when nothing matches. */
export function resolveSpec(root: string, importer: string, spec: string): string | null | undefined {
  const bare = spec.split("?")[0] ?? spec;
  let base: string;
  if (bare.startsWith("~/")) base = WEB + bare.slice(2);
  else if (bare.startsWith("./") || bare.startsWith("../")) base = NodePath.posix.normalize(NodePath.posix.join(NodePath.posix.dirname(importer), bare));
  else return null;
  if (exists(root, base)) return base;
  const stem = base.replace(/\.js$/, "");
  for (const ext of EXTENSIONS) if (exists(root, stem + ext)) return stem + ext;
  for (const ext of [".ts", ".tsx"]) if (exists(root, base + "/index" + ext)) return base + "/index" + ext;
  return undefined;
}

function walk(root: string, dir: string, out: string[]): void {
  let entries: NodeFS.Dirent[];
  try {
    entries = NodeFS.readdirSync(NodePath.join(root, dir), { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    if (entry.name === "node_modules" || entry.name === "dist") continue;
    const rel = dir + "/" + entry.name;
    if (entry.isDirectory()) walk(root, rel, out);
    else if (CODE.test(entry.name) && !/\.d\.[cm]?ts$/.test(entry.name)) out.push(rel);
  }
}

function featureOf(file: string): string | null {
  if (!file.startsWith(FEATURES_PREFIX)) return null;
  const rest = file.slice(FEATURES_PREFIX.length);
  return rest.includes("/") ? rest.slice(0, rest.indexOf("/")) : null;
}

function publicFor(target: string, site: ImportSite): string | null {
  const names = FEATURE_PUBLIC_NAMES[target];
  if (names) {
    if (site.kind === "type") return null;
    if (site.names === null) return "imports " + target + " whole; take only " + names.join(", ");
    const extra = site.names.filter((name) => !names.includes(name));
    return extra.length ? "imports " + extra.join(", ") + " from " + target + ", which features may take only " + names.join(", ") + " from" : null;
  }
  if (FEATURE_PUBLIC_PREFIXES.some((prefix) => target.startsWith(prefix)) || FEATURE_PUBLIC_FILES.includes(target)) return null;
  return "imports " + target + ", which is not a public surface for features";
}

/**
 * A computed import() (its specifier built at runtime): from a feature always a problem; from the shell a problem when it
 * is opaque, names slot-features/, or starts in a folder that holds src/slot-features/ or lies inside it.
 */
function computedImportProblem(file: string, site: ImportSite, fromFeature: boolean): string | null {
  if (fromFeature) return "import() builds its specifier at runtime (" + site.spec + "); a feature imports by a literal path";
  if (site.computed === "opaque") return "import(" + site.spec + ") loads a module the ratchets cannot see; use a string literal";
  const reaches = "; the shell reaches features only through " + FEATURE_INDEX;
  if (/(?:^|\/)slot-features\//.test(site.spec)) return "import(`" + site.spec + "`) may load a feature" + reaches;
  const head = site.spec.slice(0, site.spec.indexOf("${}"));
  let base: string;
  if (head.startsWith("~/")) base = WEB + head.slice(2);
  else if (head.startsWith("./") || head.startsWith("../")) base = NodePath.posix.join(NodePath.posix.dirname(file), head);
  else return null;
  const normal = NodePath.posix.normalize(base);
  const dir = head.endsWith("/") ? normal.replace(/\/?$/, "/") : NodePath.posix.dirname(normal) + "/";
  return dir.startsWith(FEATURES_PREFIX) || FEATURES_PREFIX.startsWith(dir) ? "import(`" + site.spec + "`) starts in " + dir + ", which holds features" + reaches : null;
}

export function featureBoundaryFindings(root: string, files: readonly string[], read: (file: string) => string): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  /** Modules the rest of the app imports too: a listed public file must be one of them. */
  const shared = new Set<string>();
  for (const file of files) {
    if (!file.startsWith(WEB) || isTestCode(file)) continue;
    const isIndex = file === FEATURE_INDEX;
    if (/\.gen\.[cm]?[jt]sx?$/.test(file) && !isIndex) continue;
    const feature = featureOf(file);
    const inSdk = file.startsWith(FEATURE_SDK_PREFIX);
    for (const site of importSites(file, read(file))) {
      if (site.computed) {
        const problem = computedImportProblem(file, site, feature !== null);
        if (problem !== null) {
          findings.push({ ratchet: feature !== null ? "feature-imports-core-internal" : "core-imports-feature", file, line: site.line, detail: problem });
        }
        continue;
      }
      const target = resolveSpec(root, file, site.spec);
      if (target === null) continue;
      const at = { file, line: site.line };
      if (target === undefined) {
        if (feature !== null) findings.push({ ratchet: "feature-imports-core-internal", ...at, detail: site.spec + " does not resolve" });
        continue;
      }
      const targetFeature = featureOf(target);
      if (feature === null) {
        if (targetFeature === null) {
          shared.add(target);
          if (inSdk && target.startsWith(WEB) && !target.startsWith(FEATURE_SDK_PREFIX) && site.kind !== "type") {
            findings.push({ ratchet: "feature-imports-core-internal", ...at, detail: "src/feature-sdk/ imports " + target + " as a value; it may import app code only as types" });
          }
          continue;
        }
        if (isIndex && site.kind === "dynamic") continue;
        findings.push({ ratchet: "core-imports-feature", ...at, detail: "imports " + target + " (" + site.kind + "); the shell reaches features only through " + FEATURE_INDEX });
        continue;
      }
      if (targetFeature === feature) continue;
      if (targetFeature !== null) {
        findings.push({ ratchet: "feature-imports-core-internal", ...at, detail: "imports another feature, " + target });
        continue;
      }
      const problem = target.startsWith(WEB) ? publicFor(target, site) : "imports " + target + " by a relative path; import packages by name";
      if (problem !== null) findings.push({ ratchet: "feature-imports-core-internal", ...at, detail: problem });
    }
  }
  for (const file of [...FEATURE_PUBLIC_FILES, ...Object.keys(FEATURE_PUBLIC_NAMES)]) {
    if (!exists(root, file)) findings.push({ ratchet: "feature-imports-core-internal", file, line: 1, detail: "listed as a public surface for features but missing: remove it from scripts/lib/ratchet-features.ts" });
    else if (!shared.has(file)) findings.push({ ratchet: "feature-imports-core-internal", file, line: 1, detail: "listed as a public surface but only features import it: move it into its feature and drop it from scripts/lib/ratchet-features.ts" });
  }
  return findings;
}

export function measureFeatureRatchets(repoRoot: string): Record<FeatureRatchetId, RatchetFinding[]> {
  const files: string[] = [];
  walk(repoRoot, "apps/web/src", files);
  const findings = featureBoundaryFindings(repoRoot, files.sort(), (file) => NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8"));
  return {
    "core-imports-feature": findings.filter((f) => f.ratchet === "core-imports-feature"),
    "feature-imports-core-internal": findings.filter((f) => f.ratchet === "feature-imports-core-internal"),
  };
}
