// @ts-check
// React shape detection: which functions are component or hook bodies (they run on every render).

import { calleeName, enclosingFunction, isValueWrapper } from "./ast.js";

/** @typedef {import("./ast.js").AstNode} AstNode */

const COMPONENT_WRAPPERS = new Set(["memo", "forwardRef", "observer"]);
const HOOK_NAME = /^use[A-Z0-9]/;
const COMPONENT_NAME = /^[A-Z]/;
const SKIPPED_KEYS = new Set(["parent", "loc", "range", "start", "end", "type"]);
/** @type {WeakMap<object, boolean>} */
const rendersCache = new WeakMap();

/** @param {AstNode} fn */
function isWrappedComponent(fn) {
  const parent = fn.parent;
  return (
    parent?.type === "CallExpression" &&
    parent.arguments[0] === fn &&
    COMPONENT_WRAPPERS.has(calleeName(parent.callee) ?? "")
  );
}

/**
 * The name a function is defined under: its own name, or the variable, assignment or object key it initializes
 * (through memo/forwardRef and type-only wrappers). Null for anonymous callbacks.
 * @param {AstNode} fn @returns {string | null}
 */
export function functionName(fn) {
  if (fn.id?.type === "Identifier") return fn.id.name;
  let parent = fn.parent;
  while (
    parent &&
    (isValueWrapper(parent) ||
      (parent.type === "CallExpression" && COMPONENT_WRAPPERS.has(calleeName(parent.callee) ?? "")))
  ) {
    parent = parent.parent;
  }
  if (parent?.type === "VariableDeclarator" && parent.id.type === "Identifier") return parent.id.name;
  if (parent?.type === "AssignmentExpression" && parent.left.type === "Identifier") return parent.left.name;
  if (parent?.type === "Property" && !parent.computed && parent.key.type === "Identifier") return parent.key.name;
  return null;
}

/**
 * "component" or "hook" when the function is a React component or hook definition, else null. A use* name counts
 * anywhere; memo/forwardRef always wrap a component; a capitalized function in a .jsx/.tsx file counts when it renders
 * JSX or calls a hook (so a capitalized helper such as EscapeRegex(text) does not).
 * @param {AstNode} fn @param {boolean} jsxFile @returns {"component" | "hook" | null}
 */
export function reactRole(fn, jsxFile) {
  const name = functionName(fn);
  if (name !== null && HOOK_NAME.test(name)) return "hook";
  if (isWrappedComponent(fn)) return "component";
  if (name !== null && jsxFile && COMPONENT_NAME.test(name) && rendersOrUsesHooks(fn)) return "component";
  return null;
}

/** Whether a function body contains JSX or a hook call (nested callbacks included). @param {AstNode} fn */
function rendersOrUsesHooks(fn) {
  const cached = rendersCache.get(fn);
  if (cached !== undefined) return cached;
  let found = false;
  /** @type {AstNode[]} */
  const stack = [fn.body];
  while (stack.length > 0 && !found) {
    const node = stack.pop();
    if (!node || typeof node.type !== "string") continue;
    if (node.type === "JSXElement" || node.type === "JSXFragment") found = true;
    else if (node.type === "CallExpression" && HOOK_NAME.test(calleeName(node.callee) ?? "")) found = true;
    for (const key of Object.keys(node)) {
      if (SKIPPED_KEYS.has(key)) continue;
      const value = node[key];
      if (Array.isArray(value)) stack.push(...value);
      else if (value && typeof value === "object" && typeof value.type === "string") stack.push(value);
    }
  }
  rendersCache.set(fn, found);
  return found;
}

/**
 * The nearest component or hook whose body contains `node`, looking through nested callbacks.
 * @param {AstNode} node @param {boolean} jsxFile
 * @returns {{ fn: AstNode, role: "component" | "hook", name: string } | null}
 */
export function enclosingReactFunction(node, jsxFile) {
  let fn = enclosingFunction(node);
  while (fn) {
    const role = reactRole(fn, jsxFile);
    if (role !== null) return { fn, role, name: functionName(fn) ?? (role === "hook" ? "hook" : "component") };
    fn = enclosingFunction(fn);
  }
  return null;
}
