// @ts-check
// goat2/no-ambiguous-react-keys: when two siblings share a key, React can leave a stale copy of one on screen (#7974).
// A bare key has no literal text of its own. A prefix ("queued-" + id) settles every report. The README lists the checks.

import { calleeName, enclosingFunction, findVariable, isValueWrapper, jsxAttributeName, staticString, unwrap, walk } from "../lib/ast.js";
import { isJsxPath, lintedPath, ruleOptions, skipsTests } from "../lib/files.js";
import { functionName, reactRole } from "../lib/react.js";

/** @typedef {import("../lib/ast.js").AstNode} AstNode */
/** @typedef {import("../lib/ast.js").RuleContext} RuleContext */
/** @typedef {{ elements: AstNode[], hidden: boolean, local: boolean }} Slot */

const LIST_CALLS = new Set(["map", "flatMap", "from"]);
const KEYLESS_VALUES = new Set(["JSXFragment", "JSXEmptyExpression", "Literal", "TemplateLiteral", "ArrayExpression", "BinaryExpression", "UnaryExpression"]);
/** What a const can hold and still show whether the key has a prefix. */
const READABLE_KEYS = new Set(["Identifier", "Literal", "TemplateLiteral", "BinaryExpression"]);
const UNSTABLE = new Set(["CallExpression", "NewExpression", "AssignmentExpression", "UpdateExpression", "AwaitExpression", "YieldExpression"]);

/** @param {AstNode} element @returns {AstNode} */
function keyOf(element) {
  const value = element.openingElement.attributes.find((/** @type {AstNode} */ attribute) => jsxAttributeName(attribute) === "key")?.value;
  return value ? unwrap(value.type === "JSXExpressionContainer" ? value.expression : value) : null;
}

/** What a const in this file holds, or null. @param {RuleContext} context @param {AstNode} identifier @returns {AstNode} */
function constValue(context, identifier) {
  const definition = findVariable(context, identifier, identifier.name)?.defs[0];
  const isConst = definition?.type === "Variable" && definition.node.id.type === "Identifier" && definition.parent?.kind === "const";
  return isConst ? definition.node.init : null;
}

/** @param {RuleContext} context @param {AstNode} key @param {number} [depth] @returns {boolean} */
function isBareKey(context, key, depth = 0) {
  const value = unwrap(key);
  if (value?.type === "Identifier") {
    const held = depth < 6 ? unwrap(constValue(context, value)) : null;
    return !READABLE_KEYS.has(held?.type) || isBareKey(context, held, depth + 1);
  }
  if (value?.type === "MemberExpression") return true;
  if (value?.type === "CallExpression") return calleeName(value.callee) === "String" && isBareKey(context, value.arguments[0], depth);
  if (value?.type !== "TemplateLiteral" || value.expressions.length !== 1) return false;
  return value.quasis.every((/** @type {AstNode} */ quasi) => quasi.value.raw === "") && isBareKey(context, value.expressions[0], depth);
}

/** Text that is equal only for keys that are always equal, or null. @param {RuleContext} context @param {AstNode} key */
function keyIdentity(context, key) {
  const text = staticString(key);
  if (text !== null) return JSON.stringify(text);
  let stable = true;
  walk(context, key, (node) => {
    if (UNSTABLE.has(node.type) && !(node.type === "CallExpression" && calleeName(node.callee) === "String")) stable = false;
  });
  return stable ? context.sourceCode.getText(key) : null;
}

/** Adds what one child can render. Branches share the slot: only one of them renders. @param {RuleContext} context @param {AstNode} expression @param {Slot} slot @param {number} [depth] */
function fillSlot(context, expression, slot, depth = 0) {
  const value = unwrap(expression);
  if (!value || KEYLESS_VALUES.has(value.type)) return;
  if (value.type === "JSXElement") slot.elements.push(value);
  else if (value.type === "LogicalExpression") {
    if (value.operator !== "&&") fillSlot(context, value.left, slot, depth + 1);
    fillSlot(context, value.right, slot, depth + 1);
  } else if (value.type === "ConditionalExpression") {
    fillSlot(context, value.consequent, slot, depth + 1);
    fillSlot(context, value.alternate, slot, depth + 1);
  } else if (value.type === "Identifier" && value.name !== "undefined") {
    const held = depth < 6 ? constValue(context, value) : null;
    if (held) {
      slot.local = true;
      fillSlot(context, held, slot, depth + 1);
    } else slot.hidden = true;
  } else if (value.type === "MemberExpression" || (value.type === "CallExpression" && !LIST_CALLS.has(calleeName(value.callee) ?? ""))) {
    slot.hidden = true;
  }
}

/** The function whose return value is this element, or null. @param {AstNode} element @returns {AstNode} */
function returningFunction(element) {
  let node = element;
  while (isValueWrapper(node.parent) || node.parent?.type === "LogicalExpression" || node.parent?.type === "ConditionalExpression") node = node.parent;
  if (node.parent?.type === "ReturnStatement") return enclosingFunction(node);
  return node.parent?.type === "ArrowFunctionExpression" && node.parent.body === node ? node.parent : null;
}

/** @param {AstNode} fn */
function isExportedHelper(fn) {
  const declaration = fn.parent?.type === "VariableDeclarator" ? fn.parent.parent : fn;
  return /^Export(?:Named|Default)Declaration$/.test(declaration.parent?.type ?? "") && functionName(fn) !== null && reactRole(fn, true) !== "component";
}

/** @param {AstNode} node */
function isListCallback(node) {
  const fn = enclosingFunction(node);
  return fn?.parent?.type === "CallExpression" && fn.parent.arguments.includes(fn) && LIST_CALLS.has(calleeName(fn.parent.callee) ?? "");
}

/** @type {import("@oxlint/plugins").Rule} */
const rule = {
  meta: {
    type: "problem",
    docs: { description: "Sibling React elements must not share a key, and a key that leaves its file or list needs a prefix of its own." },
    messages: {
      siblingKey: "Two siblings here have the key `{{key}}`, so React can keep a stale copy of one on screen. Give each its own prefix.",
      slotKey: "The key `{{key}}` sits beside a value whose key is not visible here and may be the same id. Give it a prefix.",
      helperKey: "`{{name}}` returns an element with the key `{{key}}`, which its callers cannot see beside their own. Give it a prefix, or let the caller set the key.",
      literalFallback: "An item whose key is `{{text}}` collides with this fallback. Key by a value every item has, with a prefix.",
    },
    schema: [{ type: "object", properties: { checkTests: { type: "boolean" } }, additionalProperties: false }],
  },
  create(context) {
    const path = lintedPath(context);
    if (!isJsxPath(path) || skipsTests(path, ruleOptions(context, { checkTests: false }))) return {};
    const text = (/** @type {AstNode} */ node) => context.sourceCode.getText(node);

    /** @param {AstNode} parent */
    const checkSiblings = (parent) => {
      const children = parent.children.filter((/** @type {AstNode} */ child) => child.type !== "JSXText" || child.value.trim() !== "");
      /** @type {Slot[]} */
      const slots = children.map((/** @type {AstNode} */ child) => {
        /** @type {Slot} */
        const slot = { elements: [], hidden: false, local: false };
        fillSlot(context, child.type === "JSXExpressionContainer" ? child.expression : child, slot);
        return slot;
      });
      /** @type {Map<string, Slot>} */
      const owners = new Map();
      const isSlotList = parent.type === "JSXFragment" && children.every((/** @type {AstNode} */ child) => child.type === "JSXExpressionContainer");
      for (const slot of slots) {
        for (const key of slot.elements.map(keyOf)) {
          const identity = key && keyIdentity(context, key);
          if (identity && (owners.get(identity) ?? slot) !== slot) context.report({ node: key, messageId: "siblingKey", data: { key: text(key) } });
          else if (key && isSlotList && slot.local && isBareKey(context, key) && slots.some((other) => other !== slot && other.hidden)) {
            context.report({ node: key, messageId: "slotKey", data: { key: text(key) } });
          }
          if (identity) owners.set(identity, slot);
        }
      }
    };

    return {
      JSXFragment: checkSiblings,
      JSXElement(node) {
        checkSiblings(node);
        const key = keyOf(node);
        if (!key) return;
        const fallback = key.type === "LogicalExpression" && key.operator === "||" ? staticString(key.right) : null;
        if (fallback && isListCallback(node)) context.report({ node: key, messageId: "literalFallback", data: { text: fallback } });
        const fn = returningFunction(node);
        if (fn && isExportedHelper(fn) && isBareKey(context, key)) {
          context.report({ node: key, messageId: "helperKey", data: { name: functionName(fn), key: text(key) } });
        }
      },
    };
  },
};

export default rule;
