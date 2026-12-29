// discipline-allow: pr-oversized-diff The parser and its consumers must ship together for the first policy run.
import ts from "typescript";

type Metrics = { line: number; lines: number; branches: number };
type Finding = { id: string; line: number; detail: string };

function parse(text: string, path: string) {
  return ts.createSourceFile(path, text, ts.ScriptTarget.Latest, true);
}

function lineOf(node: ts.Node) {
  const file = node.getSourceFile();
  return file.getLineAndCharacterOfPosition(node.getStart(file)).line + 1;
}

function transparent(node: ts.Node) {
  return ts.isParenthesizedExpression(node) || ts.isAsExpression(node) ||
    ts.isTypeAssertionExpression(node) || ts.isNonNullExpression(node) || ts.isSatisfiesExpression(node);
}

function unwrap(node: ts.Expression): ts.Expression {
  return transparent(node) ? unwrap(node.expression) : node;
}

function reference(node: ts.Expression): string {
  const expr = unwrap(node);
  if (ts.isIdentifier(expr)) return expr.text;
  if (expr.kind === ts.SyntaxKind.ThisKeyword) return "this";
  if (ts.isPropertyAccessExpression(expr)) return reference(expr.expression) + "." + expr.name.text;
  if (ts.isElementAccessExpression(expr) && ts.isStringLiteralLike(expr.argumentExpression)) {
    return reference(expr.expression) + "." + expr.argumentExpression.text;
  }
  return "";
}

function isBranch(node: ts.Node) {
  return ts.isIfStatement(node) || ts.isIterationStatement(node, false) || ts.isCaseClause(node) ||
    ts.isCatchClause(node) || ts.isConditionalExpression(node) ||
    (ts.isBinaryExpression(node) && [ts.SyntaxKind.AmpersandAmpersandToken, ts.SyntaxKind.BarBarToken,
      ts.SyntaxKind.QuestionQuestionToken].includes(node.operatorToken.kind));
}

function functionSite(node: ts.Node) {
  let site = node;
  while (transparent(site.parent) || (ts.isCallExpression(site.parent) && site.parent.arguments[0] === site)) {
    site = site.parent;
  }
  const owner = site.parent;
  if (ts.isVariableDeclaration(owner) || ts.isPropertyDeclaration(owner) || ts.isPropertyAssignment(owner)) {
    return owner;
  }
  return ts.isExportAssignment(owner) ? owner : node;
}

function scopeName(node: ts.Node) {
  if (ts.isConstructorDeclaration(node)) return "constructor";
  if (ts.isExportAssignment(node)) return "default";
  if (ts.isFunctionDeclaration(node)) return node.name?.text ?? "default";
  if (ts.isPropertyDeclaration(node) || ts.isMethodDeclaration(node) || ts.isGetAccessor(node) || ts.isSetAccessor(node)) {
    const kind = ts.isGetAccessor(node) ? "get " : ts.isSetAccessor(node) ? "set " : "";
    return (ts.getCombinedModifierFlags(node) & ts.ModifierFlags.Static ? "static " : "") + kind + node.name.getText();
  }
  if (ts.isClassLike(node) || ts.isModuleDeclaration(node) || ts.isVariableDeclaration(node) ||
      ts.isPropertyAssignment(node)) return node.name?.getText();
  if (ts.isFunctionExpression(node) && functionSite(node) === node) return node.name?.text;
}

// Token lines include closing braces and JSX, but never blank lines or comment trivia.
function codeLines(file: ts.SourceFile) {
  const prefix = new Uint32Array(file.getLineStarts().length + 1);
  function visit(node: ts.Node) {
    if (ts.isJSDoc(node)) return;
    if (!ts.isToken(node)) {
      for (const child of node.getChildren(file)) visit(child);
    } else if (node.getWidth(file) && node.kind !== ts.SyntaxKind.JsxText) {
      prefix[lineOf(node)] = 1;
    } else if (ts.isJsxText(node) && node.text.trim()) {
      prefix[lineOf(node)] = 1;
    }
  }
  visit(file);
  for (let i = 1; i < prefix.length; i++) prefix[i] += prefix[i - 1];
  return prefix;
}

export function measureTsFunctions(text: string, path = "file.tsx") {
  const file = parse(text, path);
  const lines = codeLines(file);
  const stats = new Map<string, Metrics>();
  function visit(node: ts.Node, scope: string): number {
    const name = scopeName(node);
    let key = name ? (scope ? scope + "." + name : name) : scope;
    let metric: Metrics | undefined;
    if (ts.isFunctionLike(node) && "body" in node && node.body) {
      const site = functionSite(node);
      if (name || site !== node) {
        const original = key;
        for (let i = 2; stats.has(key); i++) key = original + "#" + i;
        const line = lineOf(site);
        const end = file.getLineAndCharacterOfPosition(site.end - 1).line + 1;
        metric = { line, lines: lines[end] - lines[line - 1], branches: 0 };
        stats.set(key, metric);
      }
    }
    let branches = Number(isBranch(node));
    ts.forEachChild(node, child => { branches += visit(child, key); });
    if (metric) metric.branches = branches;
    return branches;
  }
  visit(file, "");
  return stats;
}

export function isWrapper(text: string, path = "file.tsx"): boolean {
  const { statements } = parse(text, path);
  const bindings = new Set<string>();
  for (const statement of statements) {
    if (!ts.isImportDeclaration(statement)) continue;
    const clause = statement.importClause;
    if (!clause) return false;
    if (clause.name) bindings.add(clause.name.text);
    const named = clause.namedBindings;
    if (named && ts.isNamespaceImport(named)) bindings.add(named.name.text);
    else if (named) for (const item of named.elements) bindings.add(item.name.text);
  }
  let exported = false;
  for (const statement of statements) {
    if (ts.isImportDeclaration(statement) || ts.isEmptyStatement(statement)) continue;
    if (ts.isExportAssignment(statement)) {
      if (!bindings.has(reference(statement.expression))) return false;
    } else if (ts.isExportDeclaration(statement)) {
      const clause = statement.exportClause;
      if (clause && ts.isNamedExports(clause) && !clause.elements.length) continue;
      if (!statement.moduleSpecifier && (!clause || !ts.isNamedExports(clause) ||
          !clause.elements.every(item => bindings.has((item.propertyName ?? item.name).text)))) return false;
    } else return false;
    exported = true;
  }
  return exported;
}

const sourceExt = /\.(?:[cm]?[jt]sx?|css|scss|html|rs|go|swift|kt|java|py|sh)$/i;
const utility = /\b(?:class(?:Name)?=|flex-(?:row|col|wrap|1)|grid-cols-\d|[pm][xy]-\d|gap-\d|rounded-(?:sm|md|lg|xl|full)|bg-(?:zinc|slate|gray|neutral|stone|red|blue|green|amber|white|black|transparent|background|card|muted|accent|primary|secondary)|text-(?:xs|sm|base|lg|xl|2xl|muted|foreground|primary)|border-(?:border|zinc|slate|gray|transparent)|font-(?:medium|semibold|bold)|tracking-|leading-|[wh]-\[|m(?:in|ax)-w-|space-[xy]-|items-(?:center|start|end)|justify-(?:between|center|start|end))/;
type Scope = { fake: boolean; sources: Set<string>; times: Set<string> };
type Report = (id: string, detail: string) => void;

function sourcePath(value: ts.Expression | undefined, scope: Scope): boolean {
  if (!value) return false;
  const expr = unwrap(value);
  if (ts.isIdentifier(expr)) return scope.sources.has(expr.text);
  if (ts.isStringLiteralLike(expr)) return sourceExt.test(expr.text) || /(?:^|\/)src\/[^.]+$/.test(expr.text);
  if (ts.isTemplateExpression(expr)) return sourceExt.test(expr.templateSpans.at(-1)?.literal.text ?? "");
  if (ts.isNewExpression(expr) && reference(expr.expression) === "URL") return sourcePath(expr.arguments?.[0], scope);
  if (ts.isPropertyAccessExpression(expr) && expr.name.text === "pathname") return sourcePath(expr.expression, scope);
  if (ts.isCallExpression(expr)) {
    const name = reference(expr.expression);
    if (/(?:^|\.)(?:join|resolve)$/.test(name)) return sourcePath(expr.arguments.at(-1), scope);
    if (/(?:^|\.)fileURLToPath$/.test(name)) return sourcePath(expr.arguments[0], scope);
  }
  return ts.isBinaryExpression(expr) && expr.operatorToken.kind === ts.SyntaxKind.PlusToken && sourcePath(expr.right, scope);
}

function contains(node: ts.Node, match: (child: ts.Node) => boolean): boolean {
  return match(node) || (!ts.isFunctionLike(node) && !!ts.forEachChild(node, child => contains(child, match)));
}

function usesTime(node: ts.Node, scope: Scope) {
  return contains(node, child => {
    if (ts.isCallExpression(child)) return /^(?:Date|performance)\.now$/.test(reference(child.expression));
    if (ts.isNewExpression(child)) return reference(child.expression) === "Date" && !child.arguments?.length;
    return ts.isIdentifier(child) && scope.times.has(child.text) &&
      !(ts.isPropertyAccessExpression(child.parent) && child.parent.name === child);
  });
}

function sameValue(left: ts.Expression, right: ts.Expression) {
  const a = unwrap(left), b = unwrap(right);
  const key = reference(a);
  if (key && !key.startsWith(".")) return key === reference(b);
  if (ts.isStringLiteralLike(a) && ts.isStringLiteralLike(b)) return a.text === b.text;
  return (ts.isNumericLiteral(a) || [ts.SyntaxKind.NullKeyword, ts.SyntaxKind.TrueKeyword,
    ts.SyntaxKind.FalseKeyword].includes(a.kind)) && a.getText() === b.getText();
}

function cssRead(node: ts.Node) {
  if (ts.isPropertyAccessExpression(node)) return /^(?:className|classList|innerHTML|outerHTML)$/.test(node.name.text);
  if (!ts.isCallExpression(node)) return false;
  const arg = node.arguments[0];
  if (!arg || !ts.isStringLiteralLike(arg)) return false;
  const name = reference(node.expression);
  return (name.endsWith(".getAttribute") && arg.text === "class") ||
    (name.endsWith(".includes") && utility.test(arg.text));
}

function assertion(call: ts.CallExpression) {
  const name = reference(call.expression);
  if (/^assert(?:\.|$)/.test(name)) {
    return { matcher: name, actual: call.arguments[0], expected: call.arguments[1], negative: false };
  }
  if (!ts.isPropertyAccessExpression(call.expression)) return;
  let target = call.expression.expression;
  let negative = false;
  while (ts.isPropertyAccessExpression(target)) {
    if (target.name.text === "not") negative = true;
    target = target.expression;
  }
  if (ts.isCallExpression(target) && /^expect(?:\.soft)?$/.test(reference(target.expression))) {
    return { matcher: call.expression.name.text, actual: target.arguments[0], expected: call.arguments[0], negative };
  }
}

function checkAssertion(call: ts.CallExpression, scope: Scope, report: Report) {
  const parts = assertion(call);
  if (!parts?.actual) return;
  const { actual, expected, matcher, negative } = parts;
  if (!negative && matcher === "toHaveBeenCalled" && !call.arguments.length) {
    report("test-bare-called", "assert the arguments, count or observable effect of the call");
  }
  if (expected && /^(?:toBe|toEqual|toStrictEqual|assert\.(?:equal|strictEqual|deepEqual|deepStrictEqual))$/.test(matcher)
      && sameValue(actual, expected)) report("test-self-assertion", "compare the result with an independent expected value");
  if (!scope.fake && (usesTime(actual, scope) || (expected && usesTime(expected, scope))) &&
      !contains(call, n => ts.isIdentifier(n) && /^(?:clock|fakeClock|testClock)$/i.test(n.text))) {
    report("test-wall-clock", "use a deterministic clock for time assertions");
  }
  if (/^toHave(?:Class|Style|ClassName)$/.test(matcher) || contains(actual, cssRead) ||
      (matcher === "toHaveAttribute" && expected && ts.isStringLiteralLike(expected) && expected.text === "class") ||
      (/^(?:toContain|toMatch|toBe|toEqual|assert)/.test(matcher) && expected &&
        ts.isStringLiteralLike(expected) && utility.test(expected.text))) {
    report("test-static-markup-or-css-class", "assert observable behavior or DOM semantics instead of markup or classes");
  }
}

function timedPolling(call: ts.CallExpression, name: string) {
  if (!/(?:^|\.)(?:poll|pollUntil|retry|retryUntil|waitFor|waitUntil|toPass)$/.test(name)) return false;
  if (/\.waitFor$/.test(name) && name !== "vi.waitFor") return false;
  const callback = call.arguments[0];
  if (name === "waitFor" && callback && (ts.isArrowFunction(callback) || ts.isFunctionExpression(callback)) &&
      contains(callback.body, node => ts.isIdentifier(node) &&
        /^(?:screen|document|querySelector(?:All)?|(?:get|find|query)(?:All)?By\w+|toBeVisible|toBeInTheDocument)$/.test(node.text))) return false;
  return call.arguments.some(arg => ts.isObjectLiteralExpression(arg) && arg.properties.some(p =>
    p.name && /^(?:timeout|timeoutMs|retries)$/.test(ts.isStringLiteralLike(p.name) ? p.name.text : p.name.getText())));
}

function skippedTest(name: string) {
  return /^(?:test|it|describe)\./.test(name) && name.split(".").some(part => /^(?:skip|skipIf|only)$/.test(part));
}

function checkCall(call: ts.CallExpression, scope: Scope, report: Report) {
  const name = reference(call.expression);
  if (/^(?:vi|jest)\.use(?:Real|Fake)Timers$/.test(name)) scope.fake = name.endsWith("FakeTimers");
  if (/^vi\.(?:mock|doMock)$/.test(name)) report("test-module-mock", "exercise the real module or inject the boundary");
  if (/(?:^|\.)readFileSync$/.test(name) && sourcePath(call.arguments[0], scope)) {
    report("test-source-oracle", "exercise the entry point instead of reading its implementation");
  }
  if (!scope.fake && /(?:^|\.)(?:sleep|delay|setTimeout)$/.test(name)) report("test-fixed-sleep", "await a ready signal or use fake timers");
  if (timedPolling(call, name)) report("test-polling-timeout", "wait for an observable completion signal");
  if (/(?:^|\.)renderTo(?:String|StaticMarkup)$/.test(name)) {
    report("test-static-markup-or-css-class", "exercise a rendered component instead of static markup");
  }
  checkAssertion(call, scope, report);
}

function installsFakeClock(statement: ts.Statement) {
  if (!ts.isExpressionStatement(statement) || !ts.isCallExpression(statement.expression)) return false;
  const call = statement.expression;
  if (!/^before(?:Each|All)$/.test(reference(call.expression))) return false;
  const setup = call.arguments[0];
  return setup && (ts.isArrowFunction(setup) || ts.isFunctionExpression(setup)) &&
    contains(setup.body, n => ts.isCallExpression(n) && /^(?:vi|jest)\.useFakeTimers$/.test(reference(n.expression)));
}

export function testQuality(text: string, path = "file.tsx"): Finding[] {
  const findings: Finding[] = [];
  function visit(node: ts.Node, scope: Scope) {
    if (ts.isBlock(node) || ts.isFunctionLike(node)) {
      scope = { fake: scope.fake, sources: new Set(scope.sources), times: new Set(scope.times) };
    }
    if (ts.isParameter(node) && ts.isIdentifier(node.name)) {
      scope.sources.delete(node.name.text);
      scope.times.delete(node.name.text);
    }
    if ((ts.isSourceFile(node) || ts.isBlock(node)) && node.statements.some(installsFakeClock)) scope.fake = true;
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      const key = node.name.text;
      if (sourcePath(node.initializer, scope)) scope.sources.add(key);
      else scope.sources.delete(key);
      if (!scope.fake && usesTime(node.initializer, scope)) scope.times.add(key);
      else scope.times.delete(key);
    }
    if (ts.isCallExpression(node) || ts.isTaggedTemplateExpression(node)) {
      const report: Report = (id, detail) => findings.push({ id, line: lineOf(node), detail });
      const target = ts.isCallExpression(node) ? node.expression : node.tag;
      if (skippedTest(reference(target))) report("test-unreasoned-skip", "remove the skip or exclusive test modifier");
      if (ts.isCallExpression(node)) checkCall(node, scope, report);
    }
    ts.forEachChild(node, child => visit(child, scope));
  }
  visit(parse(text, path), { fake: false, sources: new Set(), times: new Set() });
  return findings;
}
