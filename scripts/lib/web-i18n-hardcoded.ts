// Hard-coded UI text gate (PRD part6 complete condition 4, lane goat2_ts_p6_i18n_sweep): text a person sees in GOAT 2's
// web UI (apps/web/src with its GOAT 2 seam files, packages/*/src) comes from the 9-language GOAT 2 catalog
// (apps/web/src/i18n/translations) through webT/useWebT, or from GOAT 1's lifted catalog through gt()/<T>.
// This scanner finds English written straight into the UI:
//   - JSX text outside <T> (GOAT 1's gt-react element);
//   - string literals in visible JSX attributes (aria-label, title, placeholder, alt, label, description, ...);
//   - string literals rendered as JSX children ({cond ? "A" : "B"});
//   - title/description string literals in toastManager.add/update calls.
// A literal passed to a call (webT("key"), gt("Text"), cn("...")) is never counted: calls take keys or values.
// Text kept English on purpose (product names, example values, key names) is listed in HARDCODED_UI_KEEP with a
// reason; scripts/lib/web-i18n-hardcoded.test.ts caps the rest so it only goes down.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { LIFTED_WEB_FILES } from "./web-lift-manifest.ts";

export const HARDCODED_UI_ROOTS: readonly string[] = ["apps/web/src", "packages"];

/** JSX attributes whose value a person reads or hears. */
export const VISIBLE_ATTRIBUTES: ReadonlySet<string> = new Set([
  "aria-label",
  "aria-description",
  "aria-roledescription",
  "aria-placeholder",
  "aria-valuetext",
  "title",
  "placeholder",
  "alt",
  "label",
  "description",
  "tooltip",
  "emptyText",
  "emptyLabel",
  "confirmLabel",
  "cancelLabel",
  "actionLabel",
  "heading",
  "subtitle",
]);

const TOAST_PROPERTIES: ReadonlySet<string> = new Set(["title", "description"]);
const ENGLISH_WORD = /[A-Za-z]{2,}/;

export interface HardcodedUiText {
  readonly file: string;
  readonly line: number;
  readonly kind: string;
  readonly text: string;
}

/**
 * Seam folders holding the body of an adapted GOAT 1 lift split into modules (the "split:" lines of the retired
 * scripts/v1-lift.d; docs/PROVENANCE.md "Lift lock graduated"): their text is GOAT 1's, as it was inside the lifted file,
 * and GOAT 1's catalog translates it. A new split folder is added here by hand.
 */
export const LIFT_SPLIT_FOLDERS: readonly string[] = [
  "apps/web/src/palette/command-palette/",
  "apps/web/src/timeline/messages-timeline/",
];

/** Whether a repo-relative path is GOAT 2 UI source this gate covers. */
export function isHardcodedUiScope(file: string): boolean {
  if (!/\.(tsx?|mts|cts)$/.test(file) || /\.d\.ts$/.test(file)) return false;
  if (/\.(test|spec)\.[cm]?tsx?$/.test(file) || /(^|\/)(test|tests|__tests__|test-fixtures|e2e|node_modules|dist)\//.test(file)) {
    return false;
  }
  if (file.startsWith("apps/web/src/")) {
    if (LIFTED_WEB_FILES.has(file)) return false; // lifted GOAT 1 (apps/web/v1-lift-manifest.json)
    if (LIFT_SPLIT_FOLDERS.some((folder) => file.startsWith(folder))) return false; // body of an adapted GOAT 1 lift
    if (file.startsWith("apps/web/src/i18n/")) return false;
    if (file.startsWith("apps/web/src/bot-home/")) return false; // bot surfaces: Part 7, out of this lane
    return true;
  }
  if (file.startsWith("packages/")) {
    if (/^packages\/(?:contracts|shared|client-runtime|pen-protocol)\//.test(file)) return false; // lifted GOAT 1 packages
    return /^packages\/[^/]+\/src\//.test(file) && file.endsWith(".tsx");
  }
  return false;
}

function normalize(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

function visible(text: string): boolean {
  return ENGLISH_WORD.test(text);
}

/** Resolve a rendered identifier through its nearest lexical binding; never cross a shadowing parameter or let. */
function constantInitializer(identifier: ts.Identifier): ts.Expression | undefined {
  const name = identifier.text;
  const binds = (binding: ts.BindingName): boolean => ts.isIdentifier(binding)
    ? binding.text === name
    : binding.elements.some((element) => !ts.isOmittedExpression(element) && binds(element.name));
  for (let scope: ts.Node | undefined = identifier.parent; scope; scope = scope.parent) {
    if (ts.isFunctionLike(scope) && scope.parameters.some((parameter) => binds(parameter.name))) return undefined;
    if (ts.isCatchClause(scope) && scope.variableDeclaration && binds(scope.variableDeclaration.name)) return undefined;
    if ((ts.isForStatement(scope) || ts.isForInStatement(scope) || ts.isForOfStatement(scope)) && scope.initializer && ts.isVariableDeclarationList(scope.initializer)) {
      for (const declaration of scope.initializer.declarations) {
        if (!binds(declaration.name)) continue;
        const init = declaration.initializer;
        return (scope.initializer.flags & ts.NodeFlags.Const) && ts.isIdentifier(declaration.name) && init &&
          (ts.isStringLiteral(init) || ts.isNoSubstitutionTemplateLiteral(init) || ts.isTemplateExpression(init)) ? init : undefined;
      }
    }
    if (!ts.isSourceFile(scope) && !ts.isBlock(scope)) continue;
    for (const statement of scope.statements) {
      if (ts.isVariableStatement(statement)) {
        for (const declaration of statement.declarationList.declarations) {
          if (!binds(declaration.name)) continue;
          if (!(statement.declarationList.flags & ts.NodeFlags.Const) || !ts.isIdentifier(declaration.name)) return undefined;
          const init = declaration.initializer;
          return init && (ts.isStringLiteral(init) || ts.isNoSubstitutionTemplateLiteral(init) || ts.isTemplateExpression(init)) ? init : undefined;
        }
      } else if ((ts.isFunctionDeclaration(statement) || ts.isClassDeclaration(statement)) && statement.name?.text === name) {
        return undefined;
      }
    }
  }
  return undefined;
}

/** String literals an expression renders as text (both branches of ?:, both sides of ?? and ||, template text). */
function renderedLiterals(node: ts.Expression, out: string[]): void {
  if (ts.isIdentifier(node)) {
    const initializer = constantInitializer(node);
    if (initializer) renderedLiterals(initializer, out);
  } else if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
    out.push(node.text);
  } else if (ts.isTemplateExpression(node)) {
    out.push(node.head.text + node.templateSpans.map((span) => "{}" + span.literal.text).join(""));
  } else if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isSatisfiesExpression(node)) {
    renderedLiterals(node.expression, out);
  } else if (ts.isConditionalExpression(node)) {
    renderedLiterals(node.whenTrue, out);
    renderedLiterals(node.whenFalse, out);
  } else if (ts.isBinaryExpression(node)) {
    const op = node.operatorToken.kind;
    if (op === ts.SyntaxKind.QuestionQuestionToken || op === ts.SyntaxKind.BarBarToken || op === ts.SyntaxKind.PlusToken) {
      renderedLiterals(node.left, out);
      renderedLiterals(node.right, out);
    } else if (op === ts.SyntaxKind.AmpersandAmpersandToken) {
      renderedLiterals(node.right, out);
    }
  }
}

function tagName(node: ts.JsxElement): string {
  return node.openingElement.tagName.getText();
}

function isToastCall(node: ts.CallExpression): boolean {
  const callee = node.expression;
  return (
    ts.isPropertyAccessExpression(callee) &&
    (callee.name.text === "add" || callee.name.text === "update") &&
    /(^|\.)toastManager$/.test(callee.expression.getText())
  );
}

/** Hard-coded UI text in one source file (path relative to the repo, "/" separators). */
export function findHardcodedUiText(file: string, source: string): HardcodedUiText[] {
  const kind = file.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sf = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true, kind);
  const out: HardcodedUiText[] = [];
  const add = (node: ts.Node, what: string, text: string) => {
    const normalized = normalize(text);
    if (visible(normalized)) {
      out.push({ file, line: sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1, kind: what, text: normalized });
    }
  };
  const visit = (node: ts.Node, insideT: boolean): void => {
    if (ts.isJsxElement(node) && ["T", "style", "script"].includes(tagName(node))) insideT = true;
    if (ts.isJsxText(node) && !insideT) add(node, "text", node.text);
    if (ts.isJsxAttribute(node) && node.initializer && VISIBLE_ATTRIBUTES.has(node.name.getText(sf))) {
      const init = node.initializer;
      const literals: string[] = [];
      if (ts.isStringLiteral(init)) literals.push(init.text);
      else if (ts.isJsxExpression(init) && init.expression) renderedLiterals(init.expression, literals);
      for (const text of literals) add(node, node.name.getText(sf), text);
    }
    if (
      ts.isJsxExpression(node) &&
      node.expression &&
      !insideT &&
      (ts.isJsxElement(node.parent) || ts.isJsxFragment(node.parent))
    ) {
      const literals: string[] = [];
      renderedLiterals(node.expression, literals);
      for (const text of literals) add(node, "child", text);
    }
    if (ts.isCallExpression(node) && isToastCall(node)) {
      for (const arg of node.arguments) {
        if (!ts.isObjectLiteralExpression(arg)) continue;
        for (const prop of arg.properties) {
          if (ts.isPropertyAssignment(prop) && TOAST_PROPERTIES.has(prop.name.getText(sf))) {
            const literals: string[] = [];
            renderedLiterals(prop.initializer, literals);
            for (const text of literals) add(prop, "toast:" + prop.name.getText(sf), text);
          }
        }
      }
    }
    ts.forEachChild(node, (child) => visit(child, insideT));
  };
  visit(sf, false);
  return out;
}

export interface KeepEntry {
  readonly file: string;
  readonly text: string;
  readonly reason: string;
}

/**
 * Text that stays English on purpose. Each entry names the file, the exact text (whitespace collapsed) and why.
 * GOAT 1 (916b5ccc1b2) keeps the same kinds of text untranslated: product and provider names, example values in
 * inputs, keyboard key names and design-scene fixtures that never ship as a product surface.
 */
export const HARDCODED_UI_KEEP: readonly KeepEntry[] = [
  { file: "apps/web/src/settings/projects/AddProjectCard.tsx", text: "HTTPS", reason: "Standard Git clone protocol name." },
  { file: "apps/web/src/settings/projects/AddProjectCard.tsx", text: "SSH", reason: "Standard Git clone protocol name." },
  { file: "apps/web/src/settings/SlackAccountLinkingPanel.tsx", text: "link {}", reason: "Slack bot command and link code syntax." },
  { file: "apps/web/src/settings/SlackAccountLinkingPanel.tsx", text: "link <CODE>", reason: "Example Slack bot command syntax." },
  { file: "apps/web/src/usage/ModelPricesDialog.tsx", text: "gpt-6.1-sol", reason: "Example model identifier." },
  { file: "apps/web/src/settings/SlackSettingsPage.tsx", text: "Slack", reason: "Product name." },
  { file: "apps/web/src/settings/SlackSettingsPage.tsx", text: "xapp-...", reason: "Example Slack token prefix." },
  { file: "apps/web/src/settings/SlackSettingsPage.tsx", text: "xoxb-...", reason: "Example Slack token prefix." },
  { file: "apps/web/src/settings/SlackSetupWizard.tsx", text: "xapp-...", reason: "Example Slack token prefix." },
  { file: "apps/web/src/settings/SlackSetupWizard.tsx", text: "xoxb-...", reason: "Example Slack token prefix." },
  { file: "apps/web/src/settings/SlackSettingsPage.tsx", text: "bot-id", reason: "Example identifier." },
  { file: "apps/web/src/settings/SnapShotSettingsPage.tsx", text: "CommandOrControl+Shift+2", reason: "Example keyboard shortcut syntax." },
  { file: "apps/web/src/settings/general/GeneralBrowserSection.tsx", text: "https://example.com/search?q=%s", reason: "Example URL template." },
  { file: "apps/web/src/settings/projects/ProjectIconBadge.tsx", text: "folder", reason: "Example icon identifier." },
  { file: "apps/web/src/settings/projects/ProjectScriptsCard.tsx", text: "pnpm install && pnpm test", reason: "Example shell command." },
  { file: "apps/web/src/settings/projects/ProjectScriptsCard.tsx", text: "http://localhost:3000", reason: "Example URL." },
  { file: "apps/web/src/SkillsMcpSettingsScreen.tsx", text: "linear", reason: "Example server identifier." },
  { file: "apps/web/src/SkillsMcpSettingsScreen.tsx", text: "npx", reason: "Example executable." },
  { file: "apps/web/src/SkillsMcpSettingsScreen.tsx", text: "-y @modelcontextprotocol/server-filesystem", reason: "Example command arguments." },
  { file: "apps/web/src/SkillsMcpSettingsScreen.tsx", text: "https://mcp.example.com/sse", reason: "Example server URL." },
  { file: "apps/web/src/SkillsMcpSettingsScreen.tsx", text: "API_KEY", reason: "Example environment variable name." },
  { file: "apps/web/src/SkillsMcpSettingsScreen.tsx", text: "Authorization", reason: "Example HTTP header name." },
  { file: "apps/web/src/SkillsMcpSettingsScreen.tsx", text: "$goat:&lt;folder-name&gt;", reason: "Example skill invocation syntax." },
  { file: "apps/web/src/fleet/FleetGraphCard.tsx", text: "Esc", reason: "Keyboard key name." },
  { file: "apps/web/src/settings/machines/MachineControls.tsx", text: "GOAT {}", reason: "Product name with its version." },
  { file: "apps/web/src/composer/ComposerTriggerMenu.tsx", text: "/skill:", reason: "Command syntax is entered verbatim." },
  { file: "apps/web/src/composer/composerChipNodes.tsx", text: "model:{}/{}", reason: "Model reference syntax and identifiers are entered verbatim." },
  { file: "packages/provider-icons/src/ProviderChip.tsx", text: "Working", reason: "ProviderChip/AvatarWithChip have no importer outside packages/provider-icons; no GOAT 2 surface renders them" },
  { file: "packages/provider-icons/src/ProviderChip.tsx", text: "Needs you", reason: "ProviderChip/AvatarWithChip have no importer outside packages/provider-icons; no GOAT 2 surface renders them" },
  { file: "apps/web/src/fixture/V1Fixture.tsx", text: "Run", reason: "v1 fixture scene for the seam's lift checks (main.tsx fixture mode), not a product surface" },
  { file: "apps/web/src/fixture/V1Fixture.tsx", text: "Ran 3 commands", reason: "v1 fixture scene for the seam's lift checks (main.tsx fixture mode), not a product surface" },
  { file: "apps/web/src/fixture/V1Fixture.tsx", text: "hover", reason: "v1 fixture scene for the seam's lift checks (main.tsx fixture mode), not a product surface" },
  { file: "apps/web/src/fixture/V1Fixture.tsx", text: "Tooltip text", reason: "v1 fixture scene for the seam's lift checks (main.tsx fixture mode), not a product surface" },
  { file: "apps/web/src/fixture/V1Fixture.tsx", text: "open", reason: "v1 fixture scene for the seam's lift checks (main.tsx fixture mode), not a product surface" },
  { file: "apps/web/src/fixture/V1Fixture.tsx", text: "Popover text", reason: "v1 fixture scene for the seam's lift checks (main.tsx fixture mode), not a product surface" },
  { file: "apps/web/src/fixture/V1Fixture.tsx", text: "Heading", reason: "v1 fixture scene for the seam's lift checks (main.tsx fixture mode), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "GOAT · BOT FACES", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "One face engine for every bot.", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "The GOAT bot draws GOAT 1's head. Every other bot draws its own shape in its color, with the same eyes, states and timings. Only the eyes move.", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "Shapes", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "A member bot's body is the only thing that changes shape; the eyes sit where the shape puts them.", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "Colors", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "Zinc is the default. Red is not offered: blue means “needs you”.", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "States", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "GOAT 1's states, the same for every bot: reading sweeps the eyes, working blinks and glances, the rest hold still. A waiting face carries the blue dot.", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "Sizes", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "packages/bot-face/src/FaceGallery.tsx", text: "Reads from 64px down to 16px.", reason: "design gallery shown only by the 2D0-1 design scene (App.tsx scene), not a product surface" },
  { file: "apps/web/src/components/RightPanelTab.tsx", text: "iOS", reason: "iOS is an operating system product name." },
  { file: "apps/web/src/components/RightPanelTab.tsx", text: "Android", reason: "Android is an operating system product name." },
  { file: "apps/web/src/components/search/ProjectContentSearchDialog.tsx", text: "Aa", reason: "Example letters illustrate case-sensitive search." },
  { file: "apps/web/src/components/search/ProjectContentSearchDialog.tsx", text: "ab", reason: "Example letters illustrate whole-word search." },
  { file: "apps/web/src/paper/parts/2R-1.tsx", text: "Search", reason: "generated Paper board part (SidebarSearch); no GOAT 2 surface renders it, only the board export" },
  { file: "apps/web/src/paper/parts/2R-1.tsx", text: "Home", reason: "generated Paper board part (PanelTabs); no GOAT 2 surface renders it, only the board export" },
  { file: "apps/web/src/paper/parts/2R-1.tsx", text: "Library", reason: "generated Paper board part (PanelTabs); no GOAT 2 surface renders it, only the board export" },
  { file: "apps/web/src/paper/parts/2R-1.tsx", text: "Routines", reason: "generated Paper board part (RoutinesSection); only a test renders it, no GOAT 2 surface does" },
  { file: "apps/web/src/paper/parts/U8-1.tsx", text: "Wicked is asleep.", reason: "generated Paper board part (AsleepCard) with board fixture copy, rendered only by the U8-1 design scene (?fake=U8-1), not a product surface" },
  { file: "apps/web/src/paper/parts/U8-1.tsx", text: "New work waits until it wakes.", reason: "generated Paper board part (AsleepCard) with board fixture copy, rendered only by the U8-1 design scene (?fake=U8-1), not a product surface" },
  { file: "apps/web/src/paper/parts/U8-1.tsx", text: "Wake Wicked", reason: "generated Paper board part (AsleepCard) with board fixture copy, rendered only by the U8-1 design scene (?fake=U8-1), not a product surface" },
  { file: "apps/web/src/paper/parts/U8-1.tsx", text: "Use cc-02", reason: "generated Paper board part (AsleepCard) with board fixture copy, rendered only by the U8-1 design scene (?fake=U8-1), not a product surface" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "New bot", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "Shuffle", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "Upload", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "Name", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "What it does", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "Model", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "Shape", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "Color", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "Cancel", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/2PU-1.tsx", text: "Create bot", reason: "generated Paper board part (NewBotDialog, ShapeGrid); no GOAT 2 surface renders it, only the board export; bot-home/NewBot.tsx draws the shipped dialog from the catalog" },
  { file: "apps/web/src/paper/parts/1NEM-1.tsx", text: "Working", reason: "generated Paper board part (TlsWorkingHeader); no GOAT 2 surface renders it, only the board export" },
  { file: "apps/web/src/paper/parts/1OXX-1.tsx", text: "Queued", reason: "generated Paper board part (QueueBanner); no GOAT 2 surface renders it, only the board export" },
  { file: "apps/web/src/forge/PublishRepositoryDialog.tsx", text: "GitHub", reason: "Product name." },
  { file: "apps/web/src/forge/PublishRepositoryDialog.tsx", text: "SSH", reason: "Standard Git clone protocol name." },
  { file: "apps/web/src/forge/PublishRepositoryDialog.tsx", text: "HTTPS", reason: "Standard Git clone protocol name." },
];

function walk(dir: string, repoRoot: string, out: string[]): void {
  if (!NodeFS.existsSync(dir)) return;
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name === "dist") continue;
    const full = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, repoRoot, out);
    else out.push(NodePath.relative(repoRoot, full).split(NodePath.sep).join("/"));
  }
}

/** Every hard-coded UI text in scope, before HARDCODED_UI_KEEP is applied. */
export function scanHardcodedUiText(repoRoot: string): HardcodedUiText[] {
  const files: string[] = [];
  for (const root of HARDCODED_UI_ROOTS) walk(NodePath.join(repoRoot, root), repoRoot, files);
  const out: HardcodedUiText[] = [];
  for (const file of files.sort()) {
    if (!isHardcodedUiScope(file)) continue;
    out.push(...findHardcodedUiText(file, NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8")));
  }
  return out;
}

export interface HardcodedUiReport {
  /** Text in scope that is neither translated nor kept on purpose. */
  readonly found: readonly HardcodedUiText[];
  /** Keep entries that match nothing any more (the text moved or was translated): remove them. */
  readonly staleKeep: readonly KeepEntry[];
}

export function hardcodedUiReport(repoRoot: string, keep: readonly KeepEntry[] = HARDCODED_UI_KEEP): HardcodedUiReport {
  const all = scanHardcodedUiText(repoRoot);
  const kept = new Set(keep.map((entry) => entry.file + "\u0000" + entry.text));
  const used = new Set<string>();
  const found: HardcodedUiText[] = [];
  for (const item of all) {
    const id = item.file + "\u0000" + item.text;
    if (kept.has(id)) used.add(id);
    else found.push(item);
  }
  return { found, staleKeep: keep.filter((entry) => !used.has(entry.file + "\u0000" + entry.text)) };
}

export function formatHardcodedUiText(items: readonly HardcodedUiText[]): string {
  return items.map((item) => item.file + ":" + item.line + " " + item.kind + " " + JSON.stringify(item.text)).join("\n");
}


/**
 * The hard-coded text that was already there when this gate started (lane goat2_ts_p6_i18n_sweep): file -> texts.
 * It only shrinks. A text found that the baseline lacks is new hard-coded English and fails the gate; a baseline
 * entry that matches nothing any more (moved to the catalog) fails too until it is removed
 * (node scripts/check-web-i18n.ts --shrink-hardcoded-baseline drops those, it never adds).
 */
export const HARDCODED_UI_BASELINE = "scripts/lib/web-i18n-hardcoded-baseline.json";

export type HardcodedBaseline = Readonly<Record<string, readonly string[]>>;

export function readHardcodedBaseline(repoRoot: string): HardcodedBaseline {
  const file = NodePath.join(repoRoot, HARDCODED_UI_BASELINE);
  return NodeFS.existsSync(file) ? (JSON.parse(NodeFS.readFileSync(file, "utf8")) as HardcodedBaseline) : {};
}

export interface HardcodedBaselineCheck {
  /** Hard-coded text the baseline does not list: new English in the UI. */
  readonly added: readonly HardcodedUiText[];
  /** Baseline entries nothing matches any more: remove them (the gate only shrinks). */
  readonly stale: ReadonlyArray<{ readonly file: string; readonly text: string }>;
  /** What the baseline should be now (stale entries dropped, nothing added). */
  readonly shrunk: HardcodedBaseline;
  readonly remaining: number;
}

export function checkHardcodedBaseline(found: readonly HardcodedUiText[], baseline: HardcodedBaseline): HardcodedBaselineCheck {
  const left = new Map<string, number>();
  for (const [file, texts] of Object.entries(baseline)) {
    for (const text of texts) left.set(file + "\u0000" + text, (left.get(file + "\u0000" + text) ?? 0) + 1);
  }
  const added: HardcodedUiText[] = [];
  const kept = new Map<string, number>();
  for (const item of found) {
    const id = item.file + "\u0000" + item.text;
    const count = left.get(id) ?? 0;
    if (count > 0) {
      left.set(id, count - 1);
      kept.set(id, (kept.get(id) ?? 0) + 1);
    } else {
      added.push(item);
    }
  }
  const stale: Array<{ file: string; text: string }> = [];
  for (const [id, count] of left) {
    const [file = "", text = ""] = id.split("\u0000");
    for (let i = 0; i < count; i++) stale.push({ file, text });
  }
  const shrunk: Record<string, string[]> = {};
  let remaining = 0;
  for (const [file, texts] of Object.entries(baseline)) {
    const budget = new Map<string, number>();
    for (const text of texts) {
      const id = file + "\u0000" + text;
      if (!budget.has(id)) budget.set(id, kept.get(id) ?? 0);
    }
    const out: string[] = [];
    for (const text of texts) {
      const id = file + "\u0000" + text;
      const n = budget.get(id) ?? 0;
      if (n > 0) {
        out.push(text);
        budget.set(id, n - 1);
      }
    }
    if (out.length > 0) {
      shrunk[file] = out;
      remaining += out.length;
    }
  }
  return { added, stale, shrunk, remaining };
}

/** Builds a baseline from what is found now (used once, when the gate started). */
export function baselineOf(found: readonly HardcodedUiText[]): HardcodedBaseline {
  const out: Record<string, string[]> = {};
  for (const item of found) (out[item.file] ??= []).push(item.text);
  return out;
}

export function formatHardcodedBaseline(baseline: HardcodedBaseline): string {
  return JSON.stringify(baseline, null, 2) + "\n";
}

