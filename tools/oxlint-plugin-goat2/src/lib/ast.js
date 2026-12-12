// @ts-check
// AST helpers shared by the goat2 rules.
//
// Oxlint hands JS plugins an ESTree / TS-ESTree tree with `parent` links and without ParenthesizedExpression nodes.
// Type-only wrappers (x as T, x!, x satisfies T) and optional-chain shells (a?.b) stay in the tree, so every helper
// here looks through them before it compares shapes.

/**
 * An oxlint ESTree node. Rules narrow on `type` before they read a field, so nodes stay loosely typed.
 * @typedef {any} AstNode
 */
/** @typedef {import("@oxlint/plugins").Context} RuleContext */

const VALUE_WRAPPERS = new Set([
  "TSAsExpression",
  "TSSatisfiesExpression",
  "TSNonNullExpression",
  "TSTypeAssertion",
  "TSInstantiationExpression",
  "ParenthesizedExpression",
  "ChainExpression",
]);

const FUNCTION_TYPES = new Set(["FunctionDeclaration", "FunctionExpression", "ArrowFunctionExpression"]);

const SKIPPED_KEYS = new Set(["parent", "loc", "range", "start", "end", "type"]);

/** Calls that hand back the callback they wrap: useCallback(fn, deps) and its relatives. */
export const CALLBACK_WRAPPERS = new Set([
  "useCallback",
  "useEvent",
  "useEffectEvent",
  "useStableCallback",
  "useLatestCallback",
  "useMemoizedFn",
]);

/** @param {AstNode} node @returns {boolean} */
export function isValueWrapper(node) {
  return Boolean(node) && VALUE_WRAPPERS.has(node.type);
}

/** The expression inside type-only wrappers and optional-chain shells. @param {AstNode} node @returns {AstNode} */
export function unwrap(node) {
  let current = node;
  while (current && VALUE_WRAPPERS.has(current.type)) current = current.expression;
  return current;
}

/** @param {AstNode} node @returns {boolean} */
export function isFunction(node) {
  return Boolean(node) && FUNCTION_TYPES.has(node.type);
}

/** The nearest function around `node` (not `node` itself), or null at module scope. @param {AstNode} node @returns {AstNode} */
export function enclosingFunction(node) {
  let current = node?.parent;
  while (current) {
    if (FUNCTION_TYPES.has(current.type)) return current;
    current = current.parent;
  }
  return null;
}

/** The text of a string literal, or of a template literal without expressions. @param {AstNode} node @returns {string | null} */
export function staticString(node) {
  const value = unwrap(node);
  if (!value) return null;
  if (value.type === "Literal" && typeof value.value === "string") return value.value;
  if (value.type === "TemplateLiteral" && value.expressions.length === 0) {
    return value.quasis.map((/** @type {AstNode} */ quasi) => quasi.value.cooked ?? quasi.value.raw).join("");
  }
  return null;
}

/** @param {AstNode} node @returns {number | null} */
export function numericLiteral(node) {
  const value = unwrap(node);
  return value?.type === "Literal" && typeof value.value === "number" ? value.value : null;
}

/** The property name of a member: a.b and a["b"] give "b"; other computed members give null. @param {AstNode} member @returns {string | null} */
export function memberPropertyName(member) {
  if (!member || member.type !== "MemberExpression") return null;
  if (!member.computed && (member.property.type === "Identifier" || member.property.type === "PrivateIdentifier")) {
    return member.property.name;
  }
  return member.computed ? staticString(member.property) : null;
}

/** The called name: foo() gives "foo", a.b.foo() gives "foo". @param {AstNode} callee @returns {string | null} */
export function calleeName(callee) {
  const node = unwrap(callee);
  if (!node) return null;
  if (node.type === "Identifier") return node.name;
  return memberPropertyName(node);
}

/** "a.b.c" for a chain of identifiers, `this` and plain members, else null. @param {AstNode} node @returns {string | null} */
export function memberPath(node) {
  const value = unwrap(node);
  if (!value) return null;
  if (value.type === "Identifier") return value.name;
  if (value.type === "ThisExpression") return "this";
  if (value.type !== "MemberExpression") return null;
  const object = memberPath(value.object);
  const property = memberPropertyName(value);
  return object !== null && property !== null ? `${object}.${property}` : null;
}

/** The identifier at the root of a member chain (a in a.b.c), or null. @param {AstNode} node @returns {AstNode} */
export function rootIdentifier(node) {
  let current = unwrap(node);
  while (current && current.type === "MemberExpression") current = unwrap(current.object);
  return current && current.type === "Identifier" ? current : null;
}

/**
 * The declared variable `name` resolves to from `node`, or null for a global or undeclared name.
 * @param {RuleContext} context @param {AstNode} node @param {string} name @returns {any}
 */
export function findVariable(context, node, name) {
  /** @type {any} */
  let scope = context.sourceCode.getScope(node);
  while (scope) {
    const variable = scope.set.get(name);
    if (variable && variable.defs.length > 0) return variable;
    scope = scope.upper;
  }
  return null;
}

/**
 * The function an expression names in this file: an inline function, a function declaration, a variable bound to
 * one, or the callback inside a wrapper such as useCallback(fn, deps). Null when it cannot be followed.
 * @param {RuleContext} context @param {AstNode} expression @param {number} [depth] @returns {AstNode}
 */
export function resolveFunction(context, expression, depth = 0) {
  const node = unwrap(expression);
  if (!node || depth > 4) return null;
  if (FUNCTION_TYPES.has(node.type)) return node;
  if (node.type === "CallExpression" && CALLBACK_WRAPPERS.has(calleeName(node.callee) ?? "")) {
    return resolveFunction(context, node.arguments[0], depth + 1);
  }
  if (node.type !== "Identifier") return null;
  const definition = findVariable(context, node, node.name)?.defs[0];
  if (!definition) return null;
  if (definition.type === "FunctionName" && FUNCTION_TYPES.has(definition.node?.type)) return definition.node;
  if (definition.type === "Variable" && definition.node?.id?.type === "Identifier" && definition.node.init) {
    return resolveFunction(context, definition.node.init, depth + 1);
  }
  return null;
}

/**
 * Visits `root` and every node below it, depth first in source order. Returning false from `visit` skips the
 * children of that node.
 * @param {RuleContext} context @param {AstNode} root @param {(node: AstNode) => boolean | void} visit
 */
export function walk(context, root, visit) {
  const keys = context.sourceCode.visitorKeys;
  /** @type {AstNode[]} */
  const stack = [root];
  while (stack.length > 0) {
    const node = stack.pop();
    if (!node || typeof node.type !== "string") continue;
    if (visit(node) === false) continue;
    const childKeys = keys[node.type] ?? Object.keys(node).filter((key) => !SKIPPED_KEYS.has(key));
    for (let index = childKeys.length - 1; index >= 0; index--) {
      const value = node[/** @type {string} */ (childKeys[index])];
      if (Array.isArray(value)) {
        for (let item = value.length - 1; item >= 0; item--) stack.push(value[item]);
      } else if (value && typeof value === "object" && typeof value.type === "string") {
        stack.push(value);
      }
    }
  }
}

/** Whether `node` lies inside `container` (or is it). @param {AstNode} node @param {AstNode} container */
export function isWithin(node, container) {
  return container.range[0] <= node.range[0] && node.range[1] <= container.range[1];
}

/** "input", "motion.input" or "svg:path" for a JSX element name. @param {AstNode} name @returns {string} */
export function jsxElementName(name) {
  if (!name) return "";
  if (name.type === "JSXIdentifier") return name.name;
  if (name.type === "JSXMemberExpression") return `${jsxElementName(name.object)}.${name.property.name}`;
  if (name.type === "JSXNamespacedName") return `${name.namespace.name}:${name.name.name}`;
  return "";
}

/** The name of a JSX attribute ("" for a spread). @param {AstNode} attribute @returns {string} */
export function jsxAttributeName(attribute) {
  if (attribute?.type !== "JSXAttribute") return "";
  const name = attribute.name;
  return name.type === "JSXNamespacedName" ? `${name.namespace.name}:${name.name.name}` : name.name;
}
