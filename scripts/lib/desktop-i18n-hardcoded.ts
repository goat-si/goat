import fs from "node:fs";
import path from "node:path";
import ts from "typescript";

const VISIBLE_PROPERTIES = new Set(["label", "message", "detail", "title", "body", "buttons", "checkboxLabel"]);
/** Product/editor names remain English, as they name the installed application. */
const EDITOR_NAMES = new Set(["Cursor", "Trae", "Kiro", "VS Code", "VS Code Insiders", "VSCodium", "Zed", "Antigravity", "IntelliJ IDEA", "Aqua", "CLion", "DataGrip", "DataSpell", "GoLand", "PhpStorm", "PyCharm", "Rider", "RubyMine", "RustRover", "WebStorm", "File Manager"]);
export interface DesktopHardcoded { file: string; line: number; property: string; text: string }
function isKept(file: string, property: string, text: string): boolean {
  if (file === "apps/desktop/src/shell/externalLauncher.ts" && property === "label" && EDITOR_NAMES.has(text)) return true;
  // These are type names in the browser automation wire schema, never labels or buttons.
  if (file === "apps/desktop/src/preview/automation/AutomationPort.ts" && (text === "number" || text === "string")) return true;
  return false;
}
export function findDesktopHardcoded(file: string, source: string): DesktopHardcoded[] {
  const sf = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true, file.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const out: DesktopHardcoded[] = [];
  const add = (node: ts.Node, property: string, raw: string) => {
    const text = raw.replace(/\s+/g, " ").trim();
    if (/[A-Za-z]{2}/.test(text) && !isKept(file, property, text)) out.push({ file, line: sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1, property, text });
  };
  const rendered = (node: ts.Expression, property: string): void => {
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) add(node, property, node.text);
    else if (ts.isTemplateExpression(node)) add(node, property, node.head.text + node.templateSpans.map((span) => "{}" + span.literal.text).join(""));
    else if (ts.isArrayLiteralExpression(node)) { for (const item of node.elements) if (ts.isExpression(item)) rendered(item, property); }
    else if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression) && node.expression.name.text === "join" && ts.isArrayLiteralExpression(node.expression.expression)) rendered(node.expression.expression, property);
    else if (ts.isConditionalExpression(node)) { rendered(node.whenTrue, property); rendered(node.whenFalse, property); }
    else if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isSatisfiesExpression(node)) rendered(node.expression, property);
    else if (ts.isBinaryExpression(node) && (node.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken || node.operatorToken.kind === ts.SyntaxKind.BarBarToken || node.operatorToken.kind === ts.SyntaxKind.PlusToken)) { rendered(node.left, property); rendered(node.right, property); }
  };
  const visit = (node: ts.Node): void => {
    if (file.startsWith("apps/desktop/src/updates/") && ts.isNewExpression(node) && node.expression.getText(sf) === "Error" && node.arguments?.length === 1) {
      const argument = node.arguments[0];
      // Refusal to an untrusted IPC caller is a protocol guard, not user-facing copy.
      if (argument && !(file.endsWith("/DesktopUpdaterIpc.ts") && ts.isStringLiteral(argument) && argument.text === "Untrusted IPC sender.")) rendered(argument, "error");
    }
    if (ts.isPropertyAssignment(node) && VISIBLE_PROPERTIES.has(node.name.getText(sf))) rendered(node.initializer, node.name.getText(sf));
    ts.forEachChild(node, visit);
  };
  visit(sf);
  return out;
}
export function scanDesktopHardcoded(root: string): DesktopHardcoded[] {
  const dir = path.join(root, "apps/desktop/src");
  const out: DesktopHardcoded[] = [];
  const walk = (folder: string) => {
    for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
      const full = path.join(folder, entry.name);
      if (entry.isDirectory()) { walk(full); continue; }
      if (!/\.(?:ts|cts|tsx)$/.test(full) || /\.(?:test|spec)\./.test(full) || entry.name === "desktopText.ts") continue;
      const relative = path.relative(root, full).split(path.sep).join("/");
      out.push(...findDesktopHardcoded(relative, fs.readFileSync(full, "utf8")));
    }
  };
  walk(dir);
  return out;
}
