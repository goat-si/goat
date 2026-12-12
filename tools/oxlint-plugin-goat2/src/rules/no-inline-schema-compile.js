// @ts-check
// goat2/no-inline-schema-compile: build schemas and regular expressions once, outside render and frame callbacks.
//
// Schema.Struct({...}), z.object({...}) and new RegExp(...) build a fresh schema tree or compile a pattern every
// time they run. In a component or hook body that is every render; in a scroll, pointer-move or animation-frame
// callback it is every frame. A schema rebuilt per render also misses caches keyed by schema identity. Hoist the
// value to module scope, or memoize it with useMemo when it depends on props or state. Event handlers, effects and
// memo callbacks are not render-time and are left alone; array callbacks and render props inside a render are.

import {
  calleeName,
  enclosingFunction,
  findVariable,
  jsxAttributeName,
  memberPropertyName,
  staticString,
  unwrap,
} from "../lib/ast.js";
import { isJsxPath, lintedPath, ruleOptions, skipsTests, STRING_LIST } from "../lib/files.js";
import { functionName, reactRole } from "../lib/react.js";

/** @typedef {import("../lib/ast.js").AstNode} AstNode */
/** @typedef {import("../lib/ast.js").RuleContext} RuleContext */

const DEFAULTS = {
  schemaNamespaces: ["Schema", "S"],
  schemaBuilders: ["Struct", "TaggedStruct", "Union", "Array", "Record", "Tuple", "Class", "TaggedClass"],
  zodNamespaces: ["z"],
  zodBuilders: [
    "object",
    "strictObject",
    "looseObject",
    "array",
    "union",
    "discriminatedUnion",
    "intersection",
    "record",
    "tuple",
  ],
  regExp: true,
  checkTests: false,
};

const SCHEMA_MODULE = /^(?:effect(?:\/|$)|@effect\/schema(?:\/|$))/;
const ZOD_MODULE = /^zod(?:\/|$)/;
const FRAME_CALLEES = new Set([
  "requestAnimationFrame",
  "useFrameCallback",
  "useAnimatedStyle",
  "useAnimatedProps",
  "useDerivedValue",
  "useAnimatedReaction",
  "useAnimatedScrollHandler",
  "useAnimatedGestureHandler",
]);
const FRAME_EVENTS = new Set(["scroll", "wheel", "pointermove", "pointerrawupdate", "mousemove", "touchmove", "drag", "dragover", "resize"]);
const FRAME_PROPS = /^on(?:Scroll|Wheel|PointerMove|PointerRawUpdate|MouseMove|TouchMove|Drag|DragOver|ResponderMove)(?:Capture)?$/;
const RENDER_PROP = /^render(?:[A-Z]\w*)?$/;
const ITERATION_METHODS = new Set([
  "map",
  "flatMap",
  "filter",
  "forEach",
  "reduce",
  "reduceRight",
  "some",
  "every",
  "find",
  "findIndex",
  "findLast",
  "findLastIndex",
  "sort",
  "toSorted",
]);

/** A function that runs as part of the function around it (an IIFE, an array callback, a render prop). */
const PASS = "pass";

/** @type {import("@oxlint/plugins").Rule} */
const rule = {
  meta: {
    type: "suggestion",
    docs: {
      description:
        "Schema.Struct, z.object and new RegExp must not be built inside React render bodies, hooks or per-frame handlers.",
    },
    messages: {
      perRender:
        "`{{what}}` is built in {{where}}, so it is rebuilt on every render. Move it to module scope, or wrap it in `useMemo` when it depends on props or state.",
      perFrame:
        "`{{what}}` is built in {{where}}, so it is rebuilt on every frame. Move it to module scope, or build it once outside the handler.",
    },
    schema: [
      {
        type: "object",
        properties: {
          schemaNamespaces: STRING_LIST,
          schemaBuilders: STRING_LIST,
          zodNamespaces: STRING_LIST,
          zodBuilders: STRING_LIST,
          regExp: { type: "boolean" },
          checkTests: { type: "boolean" },
        },
        additionalProperties: false,
      },
    ],
  },
  create(context) {
    const options = ruleOptions(context, DEFAULTS);
    const path = lintedPath(context);
    if (skipsTests(path, options)) return {};
    const jsxFile = isJsxPath(path);
    const schemaNamespaces = new Set(options.schemaNamespaces);
    const schemaBuilders = new Set(options.schemaBuilders);
    const zodNamespaces = new Set(options.zodNamespaces);
    const zodBuilders = new Set(options.zodBuilders);

    /** @param {AstNode} node @param {string} what */
    const check = (node, what) => {
      let fn = enclosingFunction(node);
      while (fn !== null) {
        const place = placeOf(fn, jsxFile);
        if (place === null) return;
        if (place !== PASS) {
          context.report({ node, messageId: place.kind === "frame" ? "perFrame" : "perRender", data: { what, where: place.where } });
          return;
        }
        fn = enclosingFunction(fn);
      }
    };

    /** @param {AstNode} callee */
    const isGlobalRegExp = (callee) => {
      const node = unwrap(callee);
      return node?.type === "Identifier" && node.name === "RegExp" && findVariable(context, node, "RegExp") === null;
    };

    return {
      CallExpression(node) {
        if (options.regExp && isGlobalRegExp(node.callee)) {
          check(node, "RegExp(…)");
          return;
        }
        const callee = unwrap(node.callee);
        if (callee?.type !== "MemberExpression") return;
        const namespace = unwrap(callee.object);
        const builder = memberPropertyName(callee);
        if (namespace?.type !== "Identifier" || builder === null) return;
        if (schemaNamespaces.has(namespace.name) && schemaBuilders.has(builder) && importedFrom(context, namespace, SCHEMA_MODULE)) {
          check(node, `${namespace.name}.${builder}(…)`);
        } else if (zodNamespaces.has(namespace.name) && zodBuilders.has(builder) && importedFrom(context, namespace, ZOD_MODULE)) {
          check(node, `${namespace.name}.${builder}(…)`);
        }
      },
      NewExpression(node) {
        if (options.regExp && isGlobalRegExp(node.callee)) check(node, "new RegExp(…)");
      },
    };
  },
};

/**
 * True when the namespace is imported from a module matching `source`, or is not bound in this file at all; false
 * for a local variable that happens to share the name.
 * @param {RuleContext} context @param {AstNode} identifier @param {RegExp} source
 */
function importedFrom(context, identifier, source) {
  const definition = findVariable(context, identifier, identifier.name)?.defs[0];
  if (!definition) return true;
  if (definition.type !== "ImportBinding") return false;
  const from = definition.node?.parent?.source?.value;
  return typeof from === "string" && source.test(from);
}

/**
 * Where a function runs: a render body or hook ({ kind: "render" }), a per-frame callback ({ kind: "frame" }), part
 * of the function around it (PASS), or elsewhere (null: event handlers, effects, memo callbacks, plain helpers).
 * @param {AstNode} fn @param {boolean} jsxFile
 * @returns {{ kind: "render" | "frame", where: string } | typeof PASS | null}
 */
function placeOf(fn, jsxFile) {
  const role = reactRole(fn, jsxFile);
  if (role !== null) {
    const name = functionName(fn) ?? role;
    return { kind: "render", where: role === "hook" ? "the body of hook `" + name + "`" : "the render body of `" + name + "`" };
  }
  const parent = fn.parent;
  if (parent?.type === "CallExpression") {
    if (parent.callee === fn) return PASS;
    if (!parent.arguments.includes(fn)) return null;
    const callee = calleeName(parent.callee) ?? "";
    if (FRAME_CALLEES.has(callee)) return { kind: "frame", where: "the `" + callee + "` callback" };
    if (callee === "addEventListener") {
      const event = staticString(parent.arguments[0]);
      if (event !== null && FRAME_EVENTS.has(event)) return { kind: "frame", where: `the "${event}" listener` };
    }
    if (ITERATION_METHODS.has(callee) && unwrap(parent.callee)?.type === "MemberExpression") return PASS;
    return null;
  }
  if (parent?.type === "JSXExpressionContainer") {
    const owner = parent.parent;
    if (owner?.type === "JSXElement" || owner?.type === "JSXFragment") return PASS;
    if (owner?.type === "JSXAttribute") {
      const prop = jsxAttributeName(owner);
      if (FRAME_PROPS.test(prop)) return { kind: "frame", where: "the `" + prop + "` handler" };
      if (RENDER_PROP.test(prop)) return PASS;
    }
  }
  return null;
}

export default rule;
