// @ts-check
// goat2/store-selector-hygiene: a store hook must subscribe only to the slice its component reads.
//
// A Zustand-style hook (useThreadStore(selector), useStore(api, selector)) or an atom hook with a mapping function
// (useAtomValue(atom, fn)) re-renders its component whenever the selected value changes by reference. Four shapes
// defeat that and re-render on unrelated updates:
//   - no selector: useThreadStore() subscribes to the whole store;
//   - an identity selector: (s) => s;
//   - a whole keyed map: (s) => s.threadsById re-renders on any entry; select the entry, s.threadsById[id];
//   - a new object, array, function or iterator built on every call without a shallow comparison: the value never
//     compares equal, so every store update re-renders (and Zustand 5 loops on it). useShallow(fn) or an equality
//     function after the selector makes allocations fine.
// A store-named hook defined in this file without parameters is a snapshot hook and is left alone; snapshot hooks
// imported from elsewhere are listed in the selectorlessHooks option.

import {
  calleeName,
  findVariable,
  isFunction,
  memberPath,
  memberPropertyName,
  resolveFunction,
  rootIdentifier,
  staticString,
  unwrap,
  walk,
} from "../lib/ast.js";
import { lintedPath, ruleOptions, skipsTests, STRING_LIST } from "../lib/files.js";

/** @typedef {import("../lib/ast.js").AstNode} AstNode */
/** @typedef {import("../lib/ast.js").RuleContext} RuleContext */

const DEFAULTS = {
  /** Hooks whose first argument is the selector. */
  storeHookPattern: "^use[A-Z][A-Za-z0-9]*Store$",
  /** Names that match storeHookPattern but are not store hooks. */
  ignoreHooks: ["useSyncExternalStore", "useSyncExternalStoreWithSelector"],
  /** Store-named hooks from other files that return a snapshot and take no selector. */
  selectorlessHooks: /** @type {string[]} */ ([]),
  /** Hooks whose optional second argument maps the value: useAtomValue(atom, fn). */
  atomHooks: ["useAtomValue"],
  /** Hooks whose second argument is the selector: useStore(api, selector). */
  apiHooks: ["useStore", "useStoreWithEqualityFn"],
  /** Wrappers that compare the selected value shallowly. */
  shallowWrappers: ["useShallow"],
  /** State fields that hold a whole keyed map. */
  hotMapPattern: "ById$",
  checkTests: false,
};

/** Methods whose result is a new value on every call. */
const ALLOCATING_METHODS = new Map([
  ...["map", "filter", "flat", "flatMap", "toSorted", "toReversed", "toSpliced", "with", "split"].map(
    (name) => /** @type {[string, string]} */ ([name, "array"]),
  ),
  ...["entries", "keys", "values"].map((name) => /** @type {[string, string]} */ ([name, "iterator"])),
]);

/** Static calls whose result is a new value on every call. */
const ALLOCATING_STATICS = new Map([
  ["Object.keys", "array"],
  ["Object.values", "array"],
  ["Object.entries", "array"],
  ["Object.fromEntries", "object"],
  ["Object.groupBy", "object"],
  ["Map.groupBy", "map"],
  ["Array.from", "array"],
  ["Array.of", "array"],
  ["JSON.parse", "value"],
]);

/** @type {import("@oxlint/plugins").Rule} */
const rule = {
  meta: {
    type: "problem",
    docs: {
      description:
        "Store and atom hooks must select a stable slice: no missing or identity selectors, no whole keyed maps, no fresh allocations without a shallow comparison.",
    },
    messages: {
      missingSelector:
        "`{{hook}}()` subscribes to the whole store, so every store update re-renders this component. Pass a selector that returns only what the component reads.",
      identitySelector:
        "The `{{hook}}` selector returns the whole state, so every store update re-renders this component. Return only the fields the component reads.",
      wholeHotMap:
        "The `{{hook}}` selector subscribes to the whole `{{map}}` map, so a change to any entry re-renders this component. Look the entry up inside the selector (`state.{{map}}[id]`).",
      freshAllocation:
        "The `{{hook}}` selector builds a new {{what}} on every call, so it never compares equal and the component re-renders on every store update. Wrap it in `useShallow`, pass an equality function, or select the source and derive the value with `useMemo`.",
    },
    schema: [
      {
        type: "object",
        properties: {
          storeHookPattern: { type: "string" },
          ignoreHooks: STRING_LIST,
          selectorlessHooks: STRING_LIST,
          atomHooks: STRING_LIST,
          apiHooks: STRING_LIST,
          shallowWrappers: STRING_LIST,
          hotMapPattern: { type: "string" },
          checkTests: { type: "boolean" },
        },
        additionalProperties: false,
      },
    ],
  },
  create(context) {
    const options = ruleOptions(context, DEFAULTS);
    if (skipsTests(lintedPath(context), options)) return {};
    const storeHook = new RegExp(options.storeHookPattern, "u");
    const hotMap = new RegExp(options.hotMapPattern, "u");
    const ignored = new Set(options.ignoreHooks);
    const selectorless = new Set(options.selectorlessHooks);
    const atomHooks = new Set(options.atomHooks);
    const apiHooks = new Set(options.apiHooks);
    const shallowWrappers = new Set(options.shallowWrappers);

    return {
      CallExpression(node) {
        const hook = calleeName(node.callee);
        if (hook === null || ignored.has(hook)) return;
        const kind = atomHooks.has(hook) ? "atom" : apiHooks.has(hook) ? "api" : storeHook.test(hook) ? "store" : null;
        if (kind === null) return;
        const index = kind === "store" ? 0 : 1;
        const selector = node.arguments[index];
        if (selector === undefined) {
          if (kind === "atom" || selectorless.has(hook) || !takesSelector(context, node.callee)) return;
          context.report({ node, messageId: "missingSelector", data: { hook } });
          return;
        }
        if (selector.type === "SpreadElement") return;
        let target = unwrap(selector);
        let comparedShallowly = node.arguments.length > index + 1;
        if (target?.type === "CallExpression" && shallowWrappers.has(calleeName(target.callee) ?? "")) {
          comparedShallowly = true;
          target = target.arguments[0];
        }
        const fn = resolveFunction(context, target);
        if (fn !== null) checkSelector(context, fn, hook, hotMap, comparedShallowly);
      },
    };
  },
};

/**
 * False for a hook defined in this file without parameters (a snapshot hook); true when it takes a selector or is
 * defined elsewhere.
 * @param {RuleContext} context @param {AstNode} callee
 */
function takesSelector(context, callee) {
  const node = unwrap(callee);
  if (node?.type !== "Identifier") return true;
  const definition = findVariable(context, node, node.name)?.defs[0];
  if (!definition) return true;
  /** @type {AstNode} */
  let fn = null;
  if (definition.type === "FunctionName") fn = definition.node;
  else if (definition.type === "Variable" && definition.node?.init) {
    const init = unwrap(definition.node.init);
    if (isFunction(init)) fn = init;
  }
  return fn === null || fn.params.length > 0;
}

/**
 * @param {RuleContext} context @param {AstNode} fn @param {string} hook @param {RegExp} hotMap
 * @param {boolean} comparedShallowly
 */
function checkSelector(context, fn, hook, hotMap, comparedShallowly) {
  const param = selectorParameter(fn.params[0]);
  let reportedIdentity = false;
  for (const returned of returnedExpressions(context, fn)) {
    for (const leaf of valueLeaves(returned, [])) {
      if (param.name !== null && leaf.type === "Identifier" && leaf.name === param.name) {
        if (!reportedIdentity) context.report({ node: fn, messageId: "identitySelector", data: { hook } });
        reportedIdentity = true;
        continue;
      }
      const map = hotMapField(leaf, param, hotMap);
      if (map !== null) {
        context.report({ node: leaf, messageId: "wholeHotMap", data: { hook, map } });
        continue;
      }
      if (comparedShallowly) continue;
      const what = freshValue(leaf);
      if (what !== null) context.report({ node: leaf, messageId: "freshAllocation", data: { hook, what } });
    }
  }
}

/**
 * The selector's state parameter: its name, or for a destructured one the local names mapped to the fields.
 * @param {AstNode} param @returns {{ name: string | null, fields: Map<string, string> }}
 */
function selectorParameter(param) {
  let node = param;
  if (node?.type === "AssignmentPattern") node = node.left;
  /** @type {Map<string, string>} */
  const fields = new Map();
  if (node?.type === "Identifier") return { name: node.name, fields };
  if (node?.type === "ObjectPattern") {
    for (const property of node.properties) {
      if (property.type !== "Property" || property.computed) continue;
      const key = property.key.type === "Identifier" ? property.key.name : staticString(property.key);
      let value = property.value;
      if (value?.type === "AssignmentPattern") value = value.left;
      if (key !== null && value?.type === "Identifier") fields.set(value.name, key);
    }
  }
  return { name: null, fields };
}

/** The expressions a function returns (an arrow's expression body, or its return statements). @param {RuleContext} context @param {AstNode} fn */
function returnedExpressions(context, fn) {
  if (fn.body.type !== "BlockStatement") return [fn.body];
  /** @type {AstNode[]} */
  const returned = [];
  walk(context, fn.body, (node) => {
    if (node !== fn.body && isFunction(node)) return false;
    if (node.type === "ReturnStatement" && node.argument) returned.push(node.argument);
    return true;
  });
  return returned;
}

/**
 * The values an expression can evaluate to: both branches of a ?:, both sides of ?? and ||, the right side of &&
 * (its left side only returns a falsy value), the last expression of a sequence.
 * @param {AstNode} expression @param {AstNode[]} out @returns {AstNode[]}
 */
function valueLeaves(expression, out) {
  const node = unwrap(expression);
  if (!node) return out;
  if (node.type === "ConditionalExpression") {
    valueLeaves(node.consequent, out);
    valueLeaves(node.alternate, out);
  } else if (node.type === "LogicalExpression") {
    if (node.operator !== "&&") valueLeaves(node.left, out);
    valueLeaves(node.right, out);
  } else if (node.type === "SequenceExpression") {
    valueLeaves(node.expressions.at(-1), out);
  } else {
    out.push(node);
  }
  return out;
}

/**
 * The keyed-map field a selector returns whole (state.threadsById, state.ui.itemsById, or a destructured field),
 * else null.
 * @param {AstNode} leaf @param {{ name: string | null, fields: Map<string, string> }} param @param {RegExp} hotMap
 * @returns {string | null}
 */
function hotMapField(leaf, param, hotMap) {
  if (leaf.type === "MemberExpression") {
    const field = memberPropertyName(leaf);
    if (field === null || !hotMap.test(field)) return null;
    const root = rootIdentifier(leaf.object);
    if (root === null) return null;
    return root.name === param.name || param.fields.has(root.name) ? field : null;
  }
  if (leaf.type === "Identifier") {
    const field = param.fields.get(leaf.name);
    return field !== undefined && hotMap.test(field) ? field : null;
  }
  return null;
}

/** What a returned value allocates on every call ("object", "array", ...), or null. @param {AstNode} leaf @returns {string | null} */
function freshValue(leaf) {
  switch (leaf.type) {
    case "ObjectExpression":
      return "object";
    case "ArrayExpression":
      return "array";
    case "ArrowFunctionExpression":
    case "FunctionExpression":
      return "function";
    case "NewExpression":
      return "instance";
    case "CallExpression": {
      const callee = unwrap(leaf.callee);
      if (callee?.type === "Identifier") return callee.name === "structuredClone" ? "object" : null;
      const path = memberPath(callee);
      const fromStatic = path === null ? undefined : ALLOCATING_STATICS.get(path);
      if (fromStatic !== undefined) return fromStatic;
      const method = memberPropertyName(callee);
      if (method === "slice" && leaf.arguments.length === 0) return "array";
      return method === null ? null : (ALLOCATING_METHODS.get(method) ?? null);
    }
    default:
      return null;
  }
}

export default rule;
