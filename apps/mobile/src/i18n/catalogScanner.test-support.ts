import * as NodeModule from "node:module";

type BabelParseSync = (code: string, options: Record<string, unknown>) => unknown;

const { parseSync } = NodeModule.createRequire(import.meta.url)("@babel/core") as {
  readonly parseSync: BabelParseSync;
};

export interface ExtractedGtCall {
  readonly file: string;
  readonly line: number;
  readonly source: string;
  readonly context: string | undefined;
}

export interface GtScanResult {
  readonly literals: ReadonlyArray<ExtractedGtCall>;
  readonly nonLiterals: ReadonlyArray<string>;
  readonly invalidOptions: ReadonlyArray<string>;
}

const TRANSLATOR_HOOK_NAMES = new Set(["useGT", "useSafeGT", "useGTBase"]);
const TRANSLATOR_TYPE_NAMES = new Set(["SafeGTFn"]);

type AstNode = {
  readonly type: string;
  readonly loc?: { readonly start: { readonly line: number } } | null;
  readonly [key: string]: unknown;
};

function isNode(value: unknown): value is AstNode {
  return typeof value === "object" && value !== null && typeof (value as AstNode).type === "string";
}

function readStaticString(node: AstNode | undefined): string | null {
  if (!node) return null;
  if (node.type === "StringLiteral" && typeof node.value === "string") {
    return node.value;
  }
  if (
    node.type === "TemplateLiteral" &&
    Array.isArray(node.expressions) &&
    node.expressions.length === 0 &&
    Array.isArray(node.quasis) &&
    node.quasis.length === 1
  ) {
    const quasi = node.quasis[0] as { readonly value?: { readonly cooked?: string | null; readonly raw?: string } };
    return quasi.value?.cooked ?? quasi.value?.raw ?? null;
  }
  return null;
}

function typeNameText(node: AstNode | undefined): string | null {
  if (!node) return null;
  if (node.type === "Identifier" && typeof node.name === "string") return node.name;
  if (node.type === "TSQualifiedName" && isNode(node.right)) return typeNameText(node.right);
  return null;
}

function isTranslatorTypeNode(node: AstNode | undefined): boolean {
  if (!node) return false;
  if (node.type === "TSTypeAnnotation" && isNode(node.typeAnnotation)) {
    return isTranslatorTypeNode(node.typeAnnotation);
  }
  if (node.type === "TSParenthesizedType" && isNode(node.typeAnnotation)) {
    return isTranslatorTypeNode(node.typeAnnotation);
  }
  if (node.type === "TSUnionType" && Array.isArray(node.types)) {
    return node.types.some((member) => isNode(member) && isTranslatorTypeNode(member));
  }
  if (node.type === "TSTypeReference") {
    const name = isNode(node.typeName) ? typeNameText(node.typeName) : null;
    if (name !== null && TRANSLATOR_TYPE_NAMES.has(name)) return true;
    if (name === "ReturnType" && isNode(node.typeParameters) && Array.isArray(node.typeParameters.params)) {
      const first = node.typeParameters.params[0];
      if (isNode(first) && first.type === "TSTypeQuery" && isNode(first.exprName)) {
        const queryName = typeNameText(first.exprName);
        return queryName !== null && TRANSLATOR_HOOK_NAMES.has(queryName);
      }
    }
  }
  return false;
}

function isTranslatorInitializer(
  node: AstNode | undefined,
  translators: ReadonlySet<string>,
): boolean {
  if (!node) return false;
  if (
    node.type === "TSAsExpression" ||
    node.type === "TSSatisfiesExpression" ||
    node.type === "TSNonNullExpression" ||
    node.type === "ParenthesizedExpression"
  ) {
    return isNode(node.expression) && isTranslatorInitializer(node.expression, translators);
  }
  if (node.type === "CallExpression" && isNode(node.callee)) {
    const callee = node.callee;
    const name =
      callee.type === "Identifier" && typeof callee.name === "string"
        ? callee.name
        : callee.type === "MemberExpression" &&
            !callee.computed &&
            isNode(callee.property) &&
            callee.property.type === "Identifier" &&
            typeof callee.property.name === "string"
          ? callee.property.name
          : null;
    if (name !== null && TRANSLATOR_HOOK_NAMES.has(name)) return true;
  }
  if (node.type === "Identifier" && typeof node.name === "string") {
    return node.name === "fallbackTranslate" || translators.has(node.name);
  }
  if (
    node.type === "LogicalExpression" &&
    (node.operator === "??" || node.operator === "||")
  ) {
    return (
      (isNode(node.left) && isTranslatorInitializer(node.left, translators)) ||
      (isNode(node.right) && isTranslatorInitializer(node.right, translators))
    );
  }
  if (node.type === "ConditionalExpression") {
    return (
      (isNode(node.consequent) && isTranslatorInitializer(node.consequent, translators)) ||
      (isNode(node.alternate) && isTranslatorInitializer(node.alternate, translators))
    );
  }
  return false;
}

function collectBoundNames(pattern: AstNode | undefined, out: Set<string>): void {
  if (!pattern) return;
  if (pattern.type === "Identifier" && typeof pattern.name === "string") {
    out.add(pattern.name);
    return;
  }
  if (pattern.type === "AssignmentPattern" && isNode(pattern.left)) {
    collectBoundNames(pattern.left, out);
    return;
  }
  if (pattern.type === "RestElement" && isNode(pattern.argument)) {
    collectBoundNames(pattern.argument, out);
    return;
  }
  if (pattern.type === "ArrayPattern" && Array.isArray(pattern.elements)) {
    for (const element of pattern.elements) {
      if (isNode(element)) collectBoundNames(element, out);
    }
    return;
  }
  if (pattern.type === "ObjectPattern" && Array.isArray(pattern.properties)) {
    for (const prop of pattern.properties) {
      if (!isNode(prop)) continue;
      if (prop.type === "RestElement" && isNode(prop.argument)) {
        collectBoundNames(prop.argument, out);
      } else if (prop.type === "ObjectProperty" && isNode(prop.value)) {
        collectBoundNames(prop.value, out);
      }
    }
  }
}

function readObjectPropertyType(
  typeAnn: AstNode | undefined,
  propertyName: string,
): AstNode | undefined {
  if (!typeAnn) return undefined;
  const inner =
    typeAnn.type === "TSTypeAnnotation" && isNode(typeAnn.typeAnnotation)
      ? typeAnn.typeAnnotation
      : typeAnn;
  if (inner.type === "TSParenthesizedType" && isNode(inner.typeAnnotation)) {
    return readObjectPropertyType(inner.typeAnnotation, propertyName);
  }
  if (inner.type === "TSTypeLiteral" && Array.isArray(inner.members)) {
    for (const member of inner.members) {
      if (!isNode(member) || member.type !== "TSPropertySignature" || !isNode(member.key)) continue;
      const keyName =
        member.key.type === "Identifier" && typeof member.key.name === "string"
          ? member.key.name
          : member.key.type === "StringLiteral" && typeof member.key.value === "string"
            ? member.key.value
            : null;
      if (keyName === propertyName && isNode(member.typeAnnotation)) {
        return member.typeAnnotation;
      }
    }
  }
  return undefined;
}

function bindParameter(
  rawParam: AstNode,
  scope: Set<string>,
  outerScope: ReadonlySet<string>,
): void {
  const param =
    rawParam.type === "TSParameterProperty" && isNode(rawParam.parameter)
      ? rawParam.parameter
      : rawParam;
  const shadowed = new Set<string>();
  collectBoundNames(param, shadowed);
  for (const name of shadowed) scope.delete(name);

  const target = param.type === "AssignmentPattern" && isNode(param.left) ? param.left : param;
  const defaultInit =
    param.type === "AssignmentPattern" && isNode(param.right) ? param.right : undefined;

  if (target.type === "Identifier" && typeof target.name === "string") {
    if (
      (isNode(target.typeAnnotation) && isTranslatorTypeNode(target.typeAnnotation)) ||
      isTranslatorInitializer(defaultInit, outerScope)
    ) {
      scope.add(target.name);
    }
    return;
  }

  if (target.type === "ObjectPattern" && Array.isArray(target.properties)) {
    const objType = isNode(target.typeAnnotation) ? target.typeAnnotation : undefined;
    for (const prop of target.properties) {
      if (!isNode(prop) || prop.type !== "ObjectProperty") continue;
      const keyName = isNode(prop.key)
        ? prop.key.type === "Identifier" && typeof prop.key.name === "string"
          ? prop.key.name
          : prop.key.type === "StringLiteral" && typeof prop.key.value === "string"
            ? prop.key.value
            : null
        : null;
      const val = isNode(prop.value) ? prop.value : undefined;
      const localTarget = val?.type === "AssignmentPattern" && isNode(val.left) ? val.left : val;
      const localInit = val?.type === "AssignmentPattern" && isNode(val.right) ? val.right : undefined;
      if (!localTarget || localTarget.type !== "Identifier" || typeof localTarget.name !== "string") {
        continue;
      }
      const propType = keyName ? readObjectPropertyType(objType, keyName) : undefined;
      if (
        isTranslatorTypeNode(propType) ||
        isTranslatorInitializer(localInit, outerScope)
      ) {
        scope.add(localTarget.name);
      }
    }
  }
}

function readObjectKeyName(prop: AstNode): string | null {
  if (prop.computed) return null;
  if (!isNode(prop.key)) return null;
  if (prop.key.type === "Identifier" && typeof prop.key.name === "string") return prop.key.name;
  if (prop.key.type === "StringLiteral" && typeof prop.key.value === "string") return prop.key.value;
  return null;
}

/**
 * Scans a TypeScript/TSX source file using the Babel TypeScript/JSX AST to find every call to a
 * bound translator (`useGT`, `useSafeGT`, `SafeGTFn` parameter, or alias) while respecting lexical
 * scope shadowing and rejecting dynamic sources or dynamic `$context`/spread options.
 */
export function scanGtCallsInSource(file: string, content: string): GtScanResult {
  const ast = parseSync(content, {
    filename: file,
    babelrc: false,
    configFile: false,
    parserOpts: {
      plugins: ["typescript", "jsx"],
    },
  }) as unknown as AstNode | null;

  const literals: ExtractedGtCall[] = [];
  const nonLiterals: string[] = [];
  const invalidOptions: string[] = [];

  if (!ast || !isNode(ast.program)) {
    return { literals, nonLiterals, invalidOptions };
  }

  function inspectCall(node: AstNode, translators: ReadonlySet<string>): void {
    if (
      !isNode(node.callee) ||
      node.callee.type !== "Identifier" ||
      typeof node.callee.name !== "string" ||
      !translators.has(node.callee.name)
    ) {
      return;
    }
    const line = node.loc?.start.line ?? 0;
    const args = Array.isArray(node.arguments) ? node.arguments : [];
    const firstArg = isNode(args[0]) ? args[0] : undefined;
    if (!firstArg) {
      nonLiterals.push(`${file}:${line}: missing source argument`);
      return;
    }
    const source = readStaticString(firstArg);
    if (source === null) {
      const start = typeof firstArg.start === "number" ? firstArg.start : 0;
      const end = typeof firstArg.end === "number" ? firstArg.end : start;
      const snippet = end > start ? content.slice(start, end).slice(0, 60) : firstArg.type;
      nonLiterals.push(`${file}:${line}: ${snippet}`);
      return;
    }

    let context: string | undefined;
    const optionsArg = isNode(args[1]) ? args[1] : undefined;
    if (optionsArg !== undefined) {
      if (optionsArg.type === "ObjectExpression" && Array.isArray(optionsArg.properties)) {
        for (const prop of optionsArg.properties) {
          if (!isNode(prop)) continue;
          if (prop.type === "SpreadElement") {
            invalidOptions.push(`${file}:${line}: spread options in translator call`);
            return;
          }
          if (prop.type === "ObjectProperty") {
            const propName = readObjectKeyName(prop);
            if (propName === null) {
              invalidOptions.push(`${file}:${line}: computed property in translator options`);
              return;
            }
            if (propName === "$context") {
              if (prop.shorthand) {
                invalidOptions.push(`${file}:${line}: non-literal $context shorthand`);
                return;
              }
              const staticContext = isNode(prop.value) ? readStaticString(prop.value) : null;
              if (staticContext === null) {
                invalidOptions.push(`${file}:${line}: non-literal $context`);
                return;
              }
              context = staticContext;
            }
          }
        }
      } else {
        invalidOptions.push(`${file}:${line}: non-object-literal options (${optionsArg.type})`);
        return;
      }
    }

    literals.push({ file, line, source, context });
  }

  function visitStatementList(statements: ReadonlyArray<unknown>, parentTranslators: ReadonlySet<string>): void {
    const scope = new Set(parentTranslators);
    for (const stmt of statements) {
      if (!isNode(stmt)) continue;
      if (
        (stmt.type === "FunctionDeclaration" || stmt.type === "ClassDeclaration") &&
        isNode(stmt.id) &&
        typeof stmt.id.name === "string"
      ) {
        scope.delete(stmt.id.name);
      }
    }
    for (const stmt of statements) {
      if (!isNode(stmt)) continue;
      if (stmt.type === "VariableDeclaration" && Array.isArray(stmt.declarations)) {
        for (const decl of stmt.declarations) {
          if (!isNode(decl)) continue;
          if (isNode(decl.init)) visitNode(decl.init, scope);
          const bound = new Set<string>();
          if (isNode(decl.id)) collectBoundNames(decl.id, bound);
          for (const name of bound) scope.delete(name);
          if (
            isNode(decl.id) &&
            decl.id.type === "Identifier" &&
            typeof decl.id.name === "string" &&
            ((isNode(decl.id.typeAnnotation) && isTranslatorTypeNode(decl.id.typeAnnotation)) ||
              (isNode(decl.init) && isTranslatorInitializer(decl.init, scope)))
          ) {
            scope.add(decl.id.name);
          }
        }
        continue;
      }
      visitNode(stmt, scope);
    }
  }

  function visitChildren(node: AstNode, translators: ReadonlySet<string>): void {
    for (const [key, value] of Object.entries(node)) {
      if (key === "loc" || key === "start" || key === "end" || key === "type") continue;
      if (Array.isArray(value)) {
        for (const item of value) {
          if (isNode(item)) visitNode(item, translators);
        }
      } else if (isNode(value)) {
        visitNode(value, translators);
      }
    }
  }

  function visitNode(node: AstNode, translators: ReadonlySet<string>): void {
    if (
      (node.type === "Program" || node.type === "BlockStatement") &&
      Array.isArray(node.body)
    ) {
      visitStatementList(node.body, translators);
      return;
    }
    if (
      node.type === "FunctionDeclaration" ||
      node.type === "FunctionExpression" ||
      node.type === "ArrowFunctionExpression" ||
      node.type === "ObjectMethod" ||
      node.type === "ClassMethod" ||
      node.type === "ClassPrivateMethod"
    ) {
      const inner = new Set(translators);
      if (
        (node.type === "FunctionDeclaration" || node.type === "FunctionExpression") &&
        isNode(node.id) &&
        typeof node.id.name === "string"
      ) {
        inner.delete(node.id.name);
      }
      if (Array.isArray(node.params)) {
        for (const param of node.params) {
          if (!isNode(param)) continue;
          if (param.type === "AssignmentPattern" && isNode(param.right)) {
            visitNode(param.right, inner);
          }
          bindParameter(param, inner, translators);
        }
      }
      if (isNode(node.body)) visitNode(node.body, inner);
      return;
    }
    if (node.type === "ForStatement") {
      const inner = new Set(translators);
      if (isNode(node.init)) {
        if (node.init.type === "VariableDeclaration" && Array.isArray(node.init.declarations)) {
          for (const decl of node.init.declarations) {
            if (!isNode(decl)) continue;
            if (isNode(decl.init)) visitNode(decl.init, inner);
            const bound = new Set<string>();
            if (isNode(decl.id)) collectBoundNames(decl.id, bound);
            for (const name of bound) inner.delete(name);
            if (
              isNode(decl.id) &&
              decl.id.type === "Identifier" &&
              typeof decl.id.name === "string" &&
              ((isNode(decl.id.typeAnnotation) && isTranslatorTypeNode(decl.id.typeAnnotation)) ||
                (isNode(decl.init) && isTranslatorInitializer(decl.init, inner)))
            ) {
              inner.add(decl.id.name);
            }
          }
        } else {
          visitNode(node.init, inner);
        }
      }
      if (isNode(node.test)) visitNode(node.test, inner);
      if (isNode(node.update)) visitNode(node.update, inner);
      if (isNode(node.body)) visitNode(node.body, inner);
      return;
    }
    if (node.type === "ForInStatement" || node.type === "ForOfStatement") {
      const inner = new Set(translators);
      if (isNode(node.right)) visitNode(node.right, translators);
      if (isNode(node.left)) {
        if (node.left.type === "VariableDeclaration" && Array.isArray(node.left.declarations)) {
          for (const decl of node.left.declarations) {
            if (!isNode(decl)) continue;
            const bound = new Set<string>();
            if (isNode(decl.id)) collectBoundNames(decl.id, bound);
            for (const name of bound) inner.delete(name);
            if (
              isNode(decl.id) &&
              decl.id.type === "Identifier" &&
              typeof decl.id.name === "string" &&
              isNode(decl.id.typeAnnotation) &&
              isTranslatorTypeNode(decl.id.typeAnnotation)
            ) {
              inner.add(decl.id.name);
            }
          }
        } else {
          visitNode(node.left, inner);
        }
      }
      if (isNode(node.body)) visitNode(node.body, inner);
      return;
    }
    if (node.type === "CatchClause") {
      const inner = new Set(translators);
      if (isNode(node.param)) {
        const bound = new Set<string>();
        collectBoundNames(node.param, bound);
        for (const name of bound) inner.delete(name);
      }
      if (isNode(node.body)) visitNode(node.body, inner);
      return;
    }
    if (node.type === "CallExpression") {
      inspectCall(node, translators);
    }
    visitChildren(node, translators);
  }

  visitNode(ast.program, new Set());
  return { literals, nonLiterals, invalidOptions };
}

/**
 * Extracts ICU MessageFormat placeholder names from a message, handling quoted literals (`''`,
 * `'{'`), simple `{name}` arguments, typed `{count, number}` arguments, and nested placeholders
 * inside `plural` / `selectordinal` / `select` branches.
 */
export function extractIcuPlaceholders(message: string): ReadonlyArray<string> {
  const names = new Set<string>();

  function parseSegment(start: number, end: number): void {
    let i = start;
    let inQuotes = false;
    while (i < end) {
      const ch = message[i]!;
      if (ch === "'") {
        if (i + 1 < end && message[i + 1] === "'") {
          i += 2;
          continue;
        }
        if (inQuotes) {
          inQuotes = false;
          i += 1;
          continue;
        }
        const next = message[i + 1];
        if (next === "{" || next === "}" || next === "#") {
          inQuotes = true;
          i += 1;
          continue;
        }
        i += 1;
        continue;
      }
      if (inQuotes || ch !== "{") {
        i += 1;
        continue;
      }
      const close = findMatchingBrace(message, i, end);
      if (close === -1) break;
      parsePlaceholder(i + 1, close);
      i = close + 1;
    }
  }

  function parsePlaceholder(start: number, end: number): void {
    let cursor = skipWhitespace(message, start, end);
    const nameStart = cursor;
    while (cursor < end && !/[\s,}]/.test(message[cursor]!)) {
      cursor += 1;
    }
    const argName = message.slice(nameStart, cursor).trim();
    if (argName.length > 0) names.add(argName);

    cursor = skipWhitespace(message, cursor, end);
    if (cursor >= end || message[cursor] !== ",") return;
    cursor = skipWhitespace(message, cursor + 1, end);

    const typeStart = cursor;
    while (cursor < end && !/[\s,}]/.test(message[cursor]!)) {
      cursor += 1;
    }
    const argType = message.slice(typeStart, cursor).trim().toLowerCase();
    cursor = skipWhitespace(message, cursor, end);
    if (cursor >= end || message[cursor] !== ",") return;
    cursor += 1;

    if (argType === "plural" || argType === "selectordinal" || argType === "select") {
      parsePluralOrSelectBranches(cursor, end);
    }
  }

  function parsePluralOrSelectBranches(start: number, end: number): void {
    let cursor = start;
    while (cursor < end) {
      cursor = skipWhitespace(message, cursor, end);
      if (cursor >= end) break;
      if (message.slice(cursor, cursor + 7) === "offset:") {
        cursor += 7;
        while (cursor < end && !/\s/.test(message[cursor]!)) cursor += 1;
        continue;
      }
      while (cursor < end && !/[\s{]/.test(message[cursor]!)) cursor += 1;
      cursor = skipWhitespace(message, cursor, end);
      if (cursor >= end || message[cursor] !== "{") break;
      const branchClose = findMatchingBrace(message, cursor, end);
      if (branchClose === -1) break;
      parseSegment(cursor + 1, branchClose);
      cursor = branchClose + 1;
    }
  }

  parseSegment(0, message.length);
  return [...names].sort();
}

function skipWhitespace(text: string, start: number, end: number): number {
  let i = start;
  while (i < end && /\s/.test(text[i]!)) i += 1;
  return i;
}

function findMatchingBrace(text: string, openIndex: number, end: number): number {
  let depth = 0;
  let inQuotes = false;
  for (let i = openIndex; i < end; i += 1) {
    const ch = text[i]!;
    if (ch === "'") {
      if (i + 1 < end && text[i + 1] === "'") {
        i += 1;
        continue;
      }
      if (inQuotes) {
        inQuotes = false;
        continue;
      }
      const next = text[i + 1];
      if (next === "{" || next === "}" || next === "#") {
        inQuotes = true;
      }
      continue;
    }
    if (inQuotes) continue;
    if (ch === "{") depth += 1;
    else if (ch === "}") {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  return -1;
}
