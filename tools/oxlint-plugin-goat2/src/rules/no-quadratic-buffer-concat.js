// @ts-check
// goat2/no-quadratic-buffer-concat: grow stream accumulators once, not by re-copying them on every chunk.
//
// Inside a for / while / do-while loop or a stream "data" listener, three shapes re-copy everything collected so far
// on each pass, so reading N bytes costs O(N^2):
//   - acc = Buffer.concat([acc, chunk]);
//   - const next = new Uint8Array(acc.length + chunk.length); ...; acc = next;
//   - text += decoder.decode(chunk) (or chunk.toString(), or the chunk itself) on a string declared outside the loop.
// The accumulator must be declared outside the loop and reassigned inside it. An accumulator the loop also drains
// (a line splitter's pending = pending.slice(i), a bounded carry = window.subarray(-n), a reset to "") stays
// bounded and is left alone. Collect the chunks in an array and join them once after the loop:
// Buffer.concat(parts), parts.join(""), or one TextDecoder pass.

import {
  calleeName,
  findVariable,
  isFunction,
  isWithin,
  memberPath,
  memberPropertyName,
  numericLiteral,
  rootIdentifier,
  staticString,
  unwrap,
  walk,
} from "../lib/ast.js";
import { lintedPath, ruleOptions, skipsTests } from "../lib/files.js";

/** @typedef {import("../lib/ast.js").AstNode} AstNode */
/** @typedef {import("../lib/ast.js").RuleContext} RuleContext */

const DEFAULTS = { checkTests: false };

const LOOPS = new Set(["ForStatement", "ForInStatement", "ForOfStatement", "WhileStatement", "DoWhileStatement"]);
const LISTENER_METHODS = new Set(["on", "addListener", "prependListener"]);
const STREAM_EVENTS = new Set(["data", "readable"]);
const TYPED_ARRAYS = new Set([
  "ArrayBuffer",
  "Uint8Array",
  "Uint8ClampedArray",
  "Int8Array",
  "Uint16Array",
  "Int16Array",
  "Uint32Array",
  "Int32Array",
  "Float32Array",
  "Float64Array",
  "BigInt64Array",
  "BigUint64Array",
]);
const BUFFER_ALLOCATIONS = new Set(["Buffer.alloc", "Buffer.allocUnsafe", "Buffer.allocUnsafeSlow"]);
const LENGTH_FIELDS = new Set(["length", "byteLength"]);
const DECODE_METHODS = new Set(["decode", "toString"]);
const CHUNK_NAME = /chunk/i;
/** Calls that cut an accumulator back down: what a line splitter or a bounded window assigns. */
const DRAIN_METHODS = new Set(["slice", "subarray", "substring", "substr", "splice", "pop", "shift", "trim", "trimStart", "trimEnd"]);

/** @type {import("@oxlint/plugins").Rule} */
const rule = {
  meta: {
    type: "problem",
    docs: {
      description:
        "Loop-carried Buffer.concat, growing typed-array copies and string appends on stream accumulators are quadratic; collect chunks and join once.",
    },
    messages: {
      quadraticBytes:
        "`{{name}}` is re-copied on every pass of this loop or stream listener ({{how}}), so collecting N bytes costs O(N^2). Push the chunks into an array and join them once at the end (`Buffer.concat(parts)`).",
      quadraticString:
        "`{{name}}` grows by appending stream chunks on every pass of this loop or stream listener, which can copy the text built so far each time. Collect the chunks in an array and join them once at the end (`parts.join(\"\")`).",
    },
    schema: [{ type: "object", properties: { checkTests: { type: "boolean" } }, additionalProperties: false }],
  },
  create(context) {
    const options = ruleOptions(context, DEFAULTS);
    if (skipsTests(lintedPath(context), options)) return {};

    /** @param {AstNode} node @param {string} target @param {string} how @param {AstNode} reference */
    const reportBytes = (node, target, how, reference) => {
      const iteration = iterationScope(node);
      if (iteration === null || !carriedAcross(context, reference, target, iteration)) return false;
      if (drainedWithin(context, target, iteration)) return false;
      context.report({ node, messageId: "quadraticBytes", data: { name: target, how } });
      return true;
    };

    /** @param {AstNode} node @param {string} how */
    const checkGrowingSize = (node, how) => {
      for (const term of sumTerms(node.arguments[0], [])) {
        if (term.type !== "MemberExpression" || !LENGTH_FIELDS.has(memberPropertyName(term) ?? "")) continue;
        const target = memberPath(term.object);
        if (target !== null && reportBytes(node, target, `${how}(${target}.${memberPropertyName(term)} + …)`, term.object)) return;
      }
    };

    return {
      CallExpression(node) {
        const path = memberPath(node.callee);
        if (path !== null && BUFFER_ALLOCATIONS.has(path)) {
          checkGrowingSize(node, path);
          return;
        }
        if (path !== "Buffer.concat") return;
        const list = unwrap(node.arguments[0]);
        if (list?.type !== "ArrayExpression") return;
        for (const element of list.elements) {
          if (!element || element.type === "SpreadElement") continue;
          const target = memberPath(element);
          if (target !== null && reportBytes(node, target, "Buffer.concat([…])", element)) return;
        }
      },
      NewExpression(node) {
        const callee = unwrap(node.callee);
        if (callee?.type === "Identifier" && TYPED_ARRAYS.has(callee.name) && findVariable(context, callee, callee.name) === null) {
          checkGrowingSize(node, `new ${callee.name}`);
        }
      },
      AssignmentExpression(node) {
        /** @type {AstNode} */
        let added = null;
        const target = memberPath(node.left);
        if (target === null) return;
        if (node.operator === "+=") {
          added = node.right;
        } else if (node.operator === "=") {
          const right = unwrap(node.right);
          if (right?.type !== "BinaryExpression" || right.operator !== "+") return;
          const terms = sumTerms(right, []);
          if (!terms.some((term) => memberPath(term) === target)) return;
          added = terms.find((term) => memberPath(term) !== target) ?? null;
          if (added === null) return;
        } else {
          return;
        }
        const iteration = iterationScope(node);
        if (iteration === null) return;
        const chunk = chunkEvidence(added, iteration);
        if (chunk === null) return;
        if (unwrap(node.left).type === "Identifier") {
          const definition = findVariable(context, unwrap(node.left), target)?.defs[0];
          if (!definition || definition.type !== "Variable" || isWithin(definition.name, iteration)) return;
          const init = definition.node?.init;
          if (!isStringValue(init) && !(init == null && chunk === "strong")) return;
        } else if (chunk !== "strong" || !carriedAcross(context, node.left, target, iteration)) {
          return;
        }
        if (drainedWithin(context, target, iteration)) return;
        context.report({ node, messageId: "quadraticString", data: { name: target } });
      },
    };
  },
};

/**
 * Whether the iteration also cuts `target` back: an assignment of a slice / subarray / pop / ... result or of an
 * empty value, other than the growing assignment itself.
 * @param {RuleContext} context @param {string} target @param {AstNode} iteration
 */
function drainedWithin(context, target, iteration) {
  let drained = false;
  walk(context, iteration, (node) => {
    if (drained) return false;
    if (node.type === "AssignmentExpression" && node.operator === "=" && memberPath(node.left) === target) {
      drained = !isGrowth(node.right, target) && drains(context, node.right);
    }
    return true;
  });
  return drained;
}

/** target + x, or Buffer.concat([target, ...]). @param {AstNode} value @param {string} target */
function isGrowth(value, target) {
  const node = unwrap(value);
  if (node?.type === "BinaryExpression" && node.operator === "+") {
    return sumTerms(node, []).some((term) => memberPath(term) === target);
  }
  if (node?.type === "CallExpression" && memberPath(node.callee) === "Buffer.concat") {
    const list = unwrap(node.arguments[0]);
    return list?.type === "ArrayExpression" && list.elements.some((/** @type {AstNode} */ item) => item && memberPath(item) === target);
  }
  return false;
}

/** An empty value ("", [], Buffer.alloc(0), new Uint8Array(0)) or an expression that slices something. @param {RuleContext} context @param {AstNode} value */
function drains(context, value) {
  const node = unwrap(value);
  if (!node) return false;
  if (staticString(node) === "" || (node.type === "ArrayExpression" && node.elements.length === 0)) return true;
  if ((node.type === "CallExpression" || node.type === "NewExpression") && node.arguments.length === 1 && numericLiteral(node.arguments[0]) === 0) {
    return true;
  }
  let found = false;
  walk(context, node, (child) => {
    if (found || isFunction(child)) return false;
    if (child.type === "CallExpression" && DRAIN_METHODS.has(memberPropertyName(unwrap(child.callee)) ?? "")) found = true;
    return !found;
  });
  return found;
}

/**
 * The loop (or stream data listener) whose passes re-run `node`, without crossing another function. The init of a
 * for loop and the iterable of a for-of run once and do not count.
 * @param {AstNode} node @returns {AstNode}
 */
function iterationScope(node) {
  let child = node;
  let parent = node.parent;
  while (parent) {
    if (LOOPS.has(parent.type)) {
      const runsOnce =
        (parent.type === "ForStatement" && child === parent.init) ||
        ((parent.type === "ForOfStatement" || parent.type === "ForInStatement") && child === parent.right);
      if (!runsOnce) return parent;
    }
    if (isFunction(parent)) return isStreamListener(parent) ? parent : null;
    child = parent;
    parent = parent.parent;
  }
  return null;
}

/** stream.on("data", fn) and its relatives. @param {AstNode} fn */
function isStreamListener(fn) {
  const call = fn.parent;
  if (call?.type !== "CallExpression" || call.arguments[1] !== fn) return false;
  if (unwrap(call.callee)?.type !== "MemberExpression" || !LISTENER_METHODS.has(calleeName(call.callee) ?? "")) return false;
  const event = staticString(call.arguments[0]);
  return event !== null && STREAM_EVENTS.has(event);
}

/**
 * Whether `target` carries over between passes: its root is declared outside the iteration (or is `this`) and the
 * iteration assigns `target` again.
 * @param {RuleContext} context @param {AstNode} reference @param {string} target @param {AstNode} iteration
 */
function carriedAcross(context, reference, target, iteration) {
  const root = rootIdentifier(reference);
  if (root !== null) {
    const declared = findVariable(context, root, root.name)?.defs[0]?.name;
    if (declared && isWithin(declared, iteration)) return false;
  } else if (!target.startsWith("this.")) {
    return false;
  }
  let assigned = false;
  walk(context, iteration, (node) => {
    if (assigned) return false;
    if (node.type === "AssignmentExpression" && memberPath(node.left) === target) assigned = true;
    return true;
  });
  return assigned;
}

/** The operands of a chain of + operations. @param {AstNode} expression @param {AstNode[]} out @returns {AstNode[]} */
function sumTerms(expression, out) {
  const node = unwrap(expression);
  if (node?.type === "BinaryExpression" && node.operator === "+") {
    sumTerms(node.left, out);
    sumTerms(node.right, out);
  } else if (node) {
    out.push(node);
  }
  return out;
}

/**
 * "strong" when the appended value is a decoded chunk (x.decode(...), x.toString()) or the chunk the loop or
 * listener receives; "named" when it is only called *chunk*; null otherwise.
 * @param {AstNode} added @param {AstNode} iteration @returns {"strong" | "named" | null}
 */
function chunkEvidence(added, iteration) {
  const value = unwrap(added);
  if (!value) return null;
  if (value.type === "CallExpression" && unwrap(value.callee)?.type === "Identifier" && unwrap(value.callee).name === "String") {
    return chunkEvidence(value.arguments[0], iteration);
  }
  if (value.type === "TemplateLiteral") {
    const found = value.expressions.map((/** @type {AstNode} */ part) => chunkEvidence(part, iteration));
    return found.includes("strong") ? "strong" : found.includes("named") ? "named" : null;
  }
  if (value.type === "CallExpression" && DECODE_METHODS.has(memberPropertyName(unwrap(value.callee)) ?? "")) {
    return "strong";
  }
  if (value.type === "Identifier") {
    if (iteration.type === "ForOfStatement" && iteration.await && declaresName(iteration.left, value.name)) return "strong";
    if (isFunction(iteration) && iteration.params[0]?.type === "Identifier" && iteration.params[0].name === value.name) {
      return "strong";
    }
    return CHUNK_NAME.test(value.name) ? "named" : null;
  }
  if (value.type === "MemberExpression") return CHUNK_NAME.test(memberPropertyName(value) ?? "") ? "named" : null;
  return null;
}

/** @param {AstNode} left @param {string} name */
function declaresName(left, name) {
  if (left?.type === "Identifier") return left.name === name;
  return left?.type === "VariableDeclaration" && left.declarations[0]?.id?.type === "Identifier" && left.declarations[0].id.name === name;
}

/** A string literal or template literal initializer. @param {AstNode} init */
function isStringValue(init) {
  const value = unwrap(init);
  return Boolean(value) && (staticString(value) !== null || value.type === "TemplateLiteral");
}

export default rule;
