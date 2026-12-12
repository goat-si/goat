// @ts-check
// goat2/no-hermes-unsupported-apis: code that runs on the phone uses only what React Native's Hermes engine has.
//
// Under apps/mobile/src, packages/goat2-client and packages/client-runtime (code the phone bundles) the rule
// reports, unless feature-tested:
//   - Intl members Hermes does not ship (Intl.Segmenter, Intl.PluralRules, Intl.ListFormat, ...);
//   - globals React Native does not install (structuredClone, URLPattern);
//   - WeakRef / FinalizationRegistry: Hermes has no FinalizationRegistry, so cleanup that waits on the garbage
//     collector never runs there;
//   - import() inside a React component or hook: the React Compiler cannot compile a function that contains it.
// A use is fine under typeof, in a branch that runs only when a typeof, "in" or presence test of the same API says it
// exists (the consequent of a positive test, the alternate of a negative one, the right side of && or ||), after an
// early exit taken when the API is missing, or with a "hermes-safe: <reason>" comment on its line or the line above
// (the marker apps/mobile/src/hermesRuntimeSafety.test.ts also reads). Tests and .web.* files are skipped. The rule
// is a per-file lint check; it does not replace that reachability test, which also covers URL.canParse,
// Array.fromAsync and crypto.
// A member read (Intl.Segmenter, globalThis.structuredClone) only gives undefined where the API is missing, so the
// rule reports it where that would throw: called, constructed or read through. When the read is stored in a local
// (const C = (Intl as X).Segmenter) the rule checks the local's calls and constructions instead, and a test of the
// local (C ? new C() : null) guards them. A bare global (structuredClone) throws on any read outside typeof.

import { findVariable, isValueWrapper, memberPath, memberPropertyName, staticString, unwrap } from "../lib/ast.js";
import { isJsxPath, isUnderPrefix, lintedPath, ruleOptions, skipsTests, STRING_LIST } from "../lib/files.js";
import { enclosingReactFunction } from "../lib/react.js";

/** @typedef {import("../lib/ast.js").AstNode} AstNode */
/** @typedef {import("../lib/ast.js").RuleContext} RuleContext */

const DEFAULTS = {
  paths: ["apps/mobile/src/", "packages/goat2-client/", "packages/client-runtime/"],
  intl: ["Segmenter", "PluralRules", "RelativeTimeFormat", "ListFormat", "DurationFormat", "Locale", "DisplayNames"],
  globals: ["structuredClone", "URLPattern"],
  weakGlobals: ["WeakRef", "FinalizationRegistry"],
  dynamicImportInReact: true,
  checkTests: false,
};

const GLOBAL_OBJECTS = new Set(["globalThis", "global", "window", "self"]);
const GLOBAL_PREFIX = /^(?:globalThis|global|window|self)\./;
const HERMES_SAFE = /hermes-safe:\s*\S/;
const WEB_ONLY_FILE = /\.web\.[cm]?[jt]sx?$/;
const EXITS = new Set(["ReturnStatement", "ThrowStatement", "BreakStatement", "ContinueStatement"]);
const EQUALITY = new Set(["===", "==", "!==", "!="]);
const PRESENT = "present";
const ABSENT = "absent";

/** @type {import("@oxlint/plugins").Rule} */
const rule = {
  meta: {
    type: "problem",
    docs: {
      description:
        "Phone code must feature-test Intl members, globals and weak references Hermes lacks, and keep import() out of React components and hooks.",
    },
    messages: {
      missingIntl:
        "`{{api}}` does not exist on Hermes, React Native's engine, so using it throws on the phone. Feature-test it (`typeof {{api}} === \"function\"`) with a fallback, or mark a checked use with a `hermes-safe: <reason>` comment.",
      missingGlobal:
        "React Native on Hermes has no `{{api}}`, so this throws on the phone. Feature-test it (`typeof {{api}} === \"function\"`) with a fallback, or mark a checked use with a `hermes-safe: <reason>` comment.",
      weakReference:
        "`{{api}}` relies on the garbage collector for cleanup, and Hermes has no FinalizationRegistry, so that cleanup never runs on the phone. Bound the cache explicitly, feature-test it, or mark a checked use with a `hermes-safe: <reason>` comment.",
      dynamicImport:
        "`import()` inside the {{kind}} `{{name}}`: the React Compiler cannot compile a function that contains `import()`, so it renders uncompiled. Declare the loader at module scope (`const loadX = () => import(\"x\")`) or use a module-level `lazy()`.",
    },
    schema: [
      {
        type: "object",
        properties: {
          paths: STRING_LIST,
          intl: STRING_LIST,
          globals: STRING_LIST,
          weakGlobals: STRING_LIST,
          dynamicImportInReact: { type: "boolean" },
          checkTests: { type: "boolean" },
        },
        additionalProperties: false,
      },
    ],
  },
  create(context) {
    const options = ruleOptions(context, DEFAULTS);
    const path = lintedPath(context);
    if (skipsTests(path, options) || WEB_ONLY_FILE.test(path) || !isUnderPrefix(path, options.paths)) return {};
    const intl = new Set(options.intl);
    const globals = new Set(options.globals);
    const weakGlobals = new Set(options.weakGlobals);
    const jsxFile = isJsxPath(path);
    /** @type {Set<number> | null} */
    let safeLines = null;

    /** @param {AstNode} node */
    const markedSafe = (node) => {
      if (safeLines === null) {
        safeLines = new Set();
        for (const comment of context.sourceCode.getAllComments()) {
          if (!HERMES_SAFE.test(comment.value) || !comment.loc) continue;
          for (let line = comment.loc.start.line; line <= comment.loc.end.line; line++) safeLines.add(line);
        }
      }
      const line = node.loc.start.line;
      return safeLines.has(line) || safeLines.has(line - 1);
    };

    /** @param {AstNode} node @param {string} api @param {string} messageId */
    const report = (node, api, messageId) => {
      if (isGuarded(node, api, false) || markedSafe(node)) return;
      context.report({ node, messageId, data: { api } });
    };

    /**
     * Reports the calls, constructions and property reads of a local that holds a possibly missing API, unless a
     * test of the local guards them.
     * @param {AstNode} binding @param {string} api @param {string} messageId
     */
    const reportLocalUses = (binding, api, messageId) => {
      const variable = findVariable(context, binding, binding.name);
      if (variable === null) return;
      for (const reference of variable.references) {
        const use = reference.identifier;
        if (use === binding || !throwsWhenMissing(use)) continue;
        if (isGuarded(use, binding.name, true) || markedSafe(use)) continue;
        context.report({ node: use, messageId, data: { api } });
      }
    };

    /**
     * A member read: follow the local it is stored in, or report it where it would throw.
     * @param {AstNode} read @param {string} api @param {string} messageId
     */
    const reportRead = (read, api, messageId) => {
      let expression = read;
      while (isValueWrapper(expression.parent) && expression.parent.expression === expression) expression = expression.parent;
      const holder = expression.parent;
      if (holder?.type === "VariableDeclarator" && holder.init === expression && holder.id.type === "Identifier") {
        if (!markedSafe(read)) reportLocalUses(holder.id, api, messageId);
        return;
      }
      if (holder?.type === "AssignmentExpression" && holder.operator === "=" && holder.right === expression && holder.left.type === "Identifier") {
        if (!markedSafe(read)) reportLocalUses(holder.left, api, messageId);
        return;
      }
      if (throwsWhenMissing(read)) report(read, api, messageId);
    };

    /** Intl.X, (Intl as any).X and const { X } = Intl. @param {AstNode} intlNode */
    const checkIntl = (intlNode) => {
      let expression = intlNode;
      while (isValueWrapper(expression.parent) && expression.parent.expression === expression) expression = expression.parent;
      const parent = expression.parent;
      if (parent?.type === "MemberExpression" && parent.object === expression) {
        const member = memberPropertyName(parent);
        if (member !== null && intl.has(member)) reportRead(parent, "Intl." + member, "missingIntl");
        return;
      }
      if (parent?.type === "VariableDeclarator" && parent.init === expression && parent.id.type === "ObjectPattern") {
        for (const property of parent.id.properties) {
          if (property.type !== "Property" || property.computed) continue;
          const key = property.key.type === "Identifier" ? property.key.name : staticString(property.key);
          // A default value (const { Segmenter = Fallback } = Intl) covers a missing member.
          if (key === null || !intl.has(key) || property.value?.type === "AssignmentPattern") continue;
          if (property.value?.type !== "Identifier") report(property, "Intl." + key, "missingIntl");
          else if (!markedSafe(property)) reportLocalUses(property.value, "Intl." + key, "missingIntl");
        }
      }
    };

    /** A bare global (its read already throws) or a globalThis.X member read. @param {AstNode} node @param {string} name @param {boolean} memberRead */
    const checkGlobal = (node, name, memberRead) => {
      const messageId = globals.has(name) ? "missingGlobal" : weakGlobals.has(name) ? "weakReference" : null;
      if (messageId === null) return;
      if (memberRead) reportRead(node, name, messageId);
      else report(node, name, messageId);
    };

    return {
      "Program:exit"() {
        const globalScope = /** @type {any} */ (context.sourceCode.scopeManager).globalScope;
        /** @type {any[]} */
        const references = [...globalScope.through];
        for (const variable of globalScope.variables) {
          if (variable.defs.length === 0) references.push(...variable.references);
        }
        for (const reference of references) {
          const identifier = reference.identifier;
          if (isTypePosition(identifier)) continue;
          const name = identifier.name;
          if (name === "Intl") {
            checkIntl(identifier);
          } else if (GLOBAL_OBJECTS.has(name)) {
            let owner = identifier;
            while (isValueWrapper(owner.parent) && owner.parent.expression === owner) owner = owner.parent;
            const member = owner.parent;
            if (member?.type !== "MemberExpression" || member.object !== owner) continue;
            const property = memberPropertyName(member);
            if (property === "Intl") checkIntl(member);
            else if (property !== null) checkGlobal(member, property, true);
          } else {
            checkGlobal(identifier, name, false);
          }
        }
      },
      ImportExpression(node) {
        if (!options.dynamicImportInReact || markedSafe(node)) return;
        const owner = enclosingReactFunction(node, jsxFile);
        if (owner !== null) context.report({ node, messageId: "dynamicImport", data: { kind: owner.role, name: owner.name } });
      },
    };
  },
};

/** An identifier inside a type (typeof X in a type, a type reference), which never runs. @param {AstNode} identifier */
function isTypePosition(identifier) {
  const parent = identifier.parent;
  return typeof parent?.type === "string" && parent.type.startsWith("TS") && !isValueWrapper(parent);
}

/** A call, construction or property read of the value: what throws when it is undefined. @param {AstNode} identifier */
function throwsWhenMissing(identifier) {
  let expression = identifier;
  while (isValueWrapper(expression.parent) && expression.parent.expression === expression) expression = expression.parent;
  const parent = expression.parent;
  if (parent?.type === "NewExpression") return parent.callee === expression;
  if (parent?.type === "CallExpression") return parent.callee === expression && !parent.optional;
  return parent?.type === "MemberExpression" && parent.object === expression && !parent.optional;
}

/**
 * Whether a use is feature-tested: the operand of typeof, or code that runs only when a test of the same API proves
 * it exists: the consequent of a test that proves it when true; the alternate, the right side of || and the code after
 * an early exit of a test that proves it when false.
 * @param {AstNode} node @param {string} api @param {boolean} local the API is held in a local variable, so a plain
 *   truthiness test of it counts
 */
function isGuarded(node, api, local) {
  let current = node;
  while (isValueWrapper(current.parent) || (current.parent?.type === "MemberExpression" && current.parent.object === current)) {
    current = current.parent;
  }
  if (current.parent?.type === "UnaryExpression" && current.parent.operator === "typeof") return true;
  let child = current;
  let parent = current.parent;
  while (parent) {
    if (parent.type === "IfStatement" || parent.type === "ConditionalExpression") {
      if (child === parent.consequent && proves(parent.test, api, local, true) === PRESENT) return true;
      if (child === parent.alternate && proves(parent.test, api, local, false) === PRESENT) return true;
    } else if (parent.type === "LogicalExpression" && child === parent.right) {
      if (parent.operator === "&&" && proves(parent.left, api, local, true) === PRESENT) return true;
      if (parent.operator === "||" && proves(parent.left, api, local, false) === PRESENT) return true;
    } else if (Array.isArray(parent.body) && (parent.type === "BlockStatement" || parent.type === "Program" || parent.type === "StaticBlock")) {
      const index = parent.body.indexOf(child);
      for (let earlier = 0; earlier < index; earlier++) {
        const statement = parent.body[earlier];
        if (statement.type === "IfStatement" && exits(statement.consequent) && proves(statement.test, api, local, false) === PRESENT) {
          return true;
        }
      }
    }
    child = parent;
    parent = parent.parent;
  }
  return false;
}

/** @param {AstNode} statement */
function exits(statement) {
  if (EXITS.has(statement?.type)) return true;
  return statement?.type === "BlockStatement" && EXITS.has(statement.body.at(-1)?.type);
}

/** @param {string | null} polarity @returns {string | null} */
function flip(polarity) {
  return polarity === PRESENT ? ABSENT : polarity === ABSENT ? PRESENT : null;
}

/**
 * What a condition proves about `api` ("Intl.Segmenter", "structuredClone", or a local's name) when it evaluates to
 * `outcome`: PRESENT, ABSENT, or null when that outcome says nothing about the API. When A && B is true (or A || B is
 * false) both operands had that outcome, so either one's proof holds; otherwise both operands must agree.
 * @param {AstNode} test @param {string} api @param {boolean} local @param {boolean} outcome @returns {string | null}
 */
function proves(test, api, local, outcome) {
  const node = unwrap(test);
  if (!node) return null;
  if (node.type === "UnaryExpression" && node.operator === "!") return proves(node.argument, api, local, !outcome);
  if (node.type === "LogicalExpression" && (node.operator === "&&" || node.operator === "||")) {
    const left = proves(node.left, api, local, outcome);
    const right = proves(node.right, api, local, outcome);
    if ((node.operator === "&&") === outcome) return left ?? right;
    return left !== null && left === right ? left : null;
  }
  const whenTrue = atomPolarity(node, api, local);
  return outcome ? whenTrue : flip(whenTrue);
}

/**
 * What a single test proves when it is true: PRESENT for typeof api === "function", "Segmenter" in Intl, a truthy
 * member or local, api != null; ABSENT for typeof api === "undefined" and api == null; null otherwise.
 * @param {AstNode} node @param {string} api @param {boolean} local @returns {string | null}
 */
function atomPolarity(node, api, local) {
  if (node.type === "BinaryExpression") {
    if (node.operator === "in") return isInTest(node, api) ? PRESENT : null;
    if (!EQUALITY.has(node.operator)) return null;
    const negated = node.operator.startsWith("!");
    for (const [subject, value] of [[node.left, node.right], [node.right, node.left]]) {
      const target = unwrap(subject);
      if (target?.type === "UnaryExpression" && target.operator === "typeof" && namesApi(target.argument, api, local)) {
        const kind = staticString(value);
        if (kind === null) return null;
        const polarity = kind === "undefined" ? ABSENT : PRESENT;
        return negated ? flip(polarity) : polarity;
      }
      if (namesApi(target, api, local) && isNullish(value)) return negated ? PRESENT : ABSENT;
    }
    return null;
  }
  return (node.type === "MemberExpression" || local) && namesApi(node, api, local) ? PRESENT : null;
}

/** Whether an expression names the API: its member path (global prefix dropped), or the local. @param {AstNode} node @param {string} api @param {boolean} local */
function namesApi(node, api, local) {
  const value = unwrap(node);
  if (local) return value?.type === "Identifier" && value.name === api;
  return withoutGlobalPrefix(memberPath(value)) === api;
}

/** "Segmenter" in Intl, "structuredClone" in globalThis. @param {AstNode} node @param {string} api */
function isInTest(node, api) {
  const dot = api.lastIndexOf(".");
  if (staticString(node.left) !== api.slice(dot + 1)) return false;
  const target = memberPath(node.right);
  return dot === -1 ? target !== null && GLOBAL_OBJECTS.has(target) : withoutGlobalPrefix(target) === api.slice(0, dot);
}

/** null, undefined or void 0. @param {AstNode} node */
function isNullish(node) {
  const value = unwrap(node);
  return (
    (value?.type === "Literal" && value.value === null) ||
    (value?.type === "Identifier" && value.name === "undefined") ||
    (value?.type === "UnaryExpression" && value.operator === "void")
  );
}

/** @param {string | null} path */
function withoutGlobalPrefix(path) {
  return path === null ? null : path.replace(GLOBAL_PREFIX, "");
}

export default rule;


