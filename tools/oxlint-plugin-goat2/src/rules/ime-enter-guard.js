// @ts-check
// goat2/ime-enter-guard: an Enter handler on a text field must ignore the keys of an IME composition.
//
// Korean, Japanese and Chinese input methods build a character over several keystrokes. The Enter that commits the
// composition also reaches the field as a keydown, with `isComposing === true` (`keyCode === 229` in older
// engines), so a handler that sends, submits or adds a row on Enter fires in the middle of a word. The rule reads
// `onKeyDown` / `onKeyPress` on text <input>, <textarea> and contentEditable elements: when the handler compares
// the key with "Enter" (or keyCode 13) and never reads a composition flag, it reports. Handlers can be inline, a
// function in this file or useCallback(fn); helpers they call in this file are read too. An element that tracks
// composition itself (onCompositionStart/End) and the wrappers that guard it (<ImeInput>, <ImeTextarea>, the
// composer editor) are exempt. A member element (<motion.input>) counts by its last name.

import {
  jsxAttributeName,
  jsxElementName,
  memberPropertyName,
  numericLiteral,
  resolveFunction,
  staticString,
  unwrap,
  walk,
} from "../lib/ast.js";
import { lintedPath, ruleOptions, skipsTests, STRING_LIST } from "../lib/files.js";

/** @typedef {import("../lib/ast.js").AstNode} AstNode */
/** @typedef {import("../lib/ast.js").RuleContext} RuleContext */

const DEFAULTS = {
  /** Components that render a native text field and pass key handlers to it. */
  components: /** @type {string[]} */ ([]),
  /** Components that guard composition themselves. */
  exemptComponents: ["ImeInput", "ImeTextarea", "ComposerPromptEditor"],
  /** Helper functions that test for a composing key event. */
  guardFunctions: ["isImeComposingEvent", "isImeComposingKeyEvent"],
  checkTests: false,
};

const KEY_HANDLERS = new Set(["onKeyDown", "onKeyPress", "onKeyDownCapture", "onKeyPressCapture"]);
const COMPOSITION_HANDLER = /^onComposition(?:Start|Update|End)(?:Capture)?$/;
const CONTENT_EDITABLE = /^contenteditable$/i;
const NON_TEXT_INPUT_TYPES = new Set([
  "button",
  "checkbox",
  "color",
  "date",
  "datetime-local",
  "file",
  "hidden",
  "image",
  "month",
  "number",
  "password",
  "radio",
  "range",
  "reset",
  "submit",
  "time",
  "week",
]);
const ENTER_KEYS = new Set(["Enter", "NumpadEnter"]);
const KEY_CODE_FIELDS = new Set(["keyCode", "which", "charCode"]);
const EQUALITY = new Set(["===", "==", "!==", "!="]);
/** isComposing, composingRef, imeComposing, compositionRef(s), compositionStateRef, isInComposition, isIme(...); not compositionId. */
const COMPOSITION_NAME = /composing|^(?:is)?(?:in)?composition(?:active|open|started|state)?(?:refs?)?$|^is_?ime/i;
/** How many functions (the handler and the helpers it calls) one handler check reads at most. */
const MAX_FUNCTIONS = 6;

/** @type {import("@oxlint/plugins").Rule} */
const rule = {
  meta: {
    type: "problem",
    docs: {
      description:
        "Enter key handlers on text inputs, textareas and contentEditable elements must skip IME composition key events.",
    },
    messages: {
      missingGuard:
        "`{{handler}}` on <{{element}}> acts on Enter without an IME composition guard. With Korean, Japanese or Chinese input the Enter that commits a composition fires it mid-word. Return early when `event.nativeEvent.isComposing` (or `keyCode === 229`) is true, or use <ImeInput> / <ImeTextarea>.",
    },
    schema: [
      {
        type: "object",
        properties: {
          components: STRING_LIST,
          exemptComponents: STRING_LIST,
          guardFunctions: STRING_LIST,
          checkTests: { type: "boolean" },
        },
        additionalProperties: false,
      },
    ],
  },
  create(context) {
    const options = ruleOptions(context, DEFAULTS);
    if (skipsTests(lintedPath(context), options)) return {};
    const components = new Set(options.components);
    const exempt = new Set(options.exemptComponents);
    const guards = new Set(options.guardFunctions);

    return {
      JSXOpeningElement(node) {
        const element = jsxElementName(node.name);
        if (exempt.has(element)) return;
        /** @type {AstNode[]} */
        const attributes = node.attributes.filter((/** @type {AstNode} */ item) => item.type === "JSXAttribute");
        const base = element.slice(element.lastIndexOf(".") + 1);
        if (!isTextField(components.has(element) ? element : base, attributes, components)) return;
        if (attributes.some((attribute) => COMPOSITION_HANDLER.test(jsxAttributeName(attribute)))) return;
        for (const attribute of attributes) {
          const handler = jsxAttributeName(attribute);
          if (!KEY_HANDLERS.has(handler) || attribute.value?.type !== "JSXExpressionContainer") continue;
          const fn = resolveFunction(context, attribute.value.expression);
          if (fn === null) continue;
          const found = scanHandler(context, fn, guards);
          if (found.enter && !found.guard) {
            context.report({ node: attribute, messageId: "missingGuard", data: { handler, element } });
          }
        }
      },
    };
  },
};

/** @param {string} element @param {AstNode[]} attributes @param {Set<string>} components */
function isTextField(element, attributes, components) {
  if (element === "textarea") return true;
  if (element === "input" || components.has(element)) {
    const type = attributes.find((attribute) => jsxAttributeName(attribute) === "type");
    const value = type === undefined ? "text" : attributeValue(type);
    return value === null || !NON_TEXT_INPUT_TYPES.has(value.toLowerCase());
  }
  if (!/^[a-z]/.test(element)) return false;
  const editable = attributes.find((attribute) => CONTENT_EDITABLE.test(jsxAttributeName(attribute)));
  return editable !== undefined && attributeValue(editable) !== "false";
}

/**
 * A JSX attribute's static value: "true" for a bare attribute, the text of a literal, or null when it is computed.
 * @param {AstNode} attribute @returns {string | null}
 */
function attributeValue(attribute) {
  const value = attribute.value;
  if (value === null || value === undefined) return "true";
  if (value.type === "Literal") return String(value.value);
  if (value.type !== "JSXExpressionContainer") return null;
  const expression = unwrap(value.expression);
  if (expression?.type === "Literal") return String(expression.value);
  return staticString(expression);
}

/**
 * Whether the handler (and the helpers it calls in this file) tests for Enter, and whether it reads a composition
 * flag: isComposing, a composing ref or helper, keyCode 229 or the "Process" key.
 * @param {RuleContext} context @param {AstNode} fn @param {Set<string>} guards
 */
function scanHandler(context, fn, guards) {
  const found = { enter: false, guard: false };
  /** @type {Set<AstNode>} */
  const seen = new Set();
  /** @type {AstNode[]} */
  const queue = [fn];
  while (queue.length > 0 && seen.size < MAX_FUNCTIONS) {
    const current = queue.shift();
    if (seen.has(current)) continue;
    seen.add(current);
    walk(context, current.body, (node) => {
      if (node.type === "Identifier") {
        if (COMPOSITION_NAME.test(node.name) || guards.has(node.name)) found.guard = true;
      } else if (node.type === "Literal") {
        if (node.value === 229 || node.value === "Process") found.guard = true;
      } else if (node.type === "BinaryExpression" && EQUALITY.has(node.operator)) {
        if (comparesEnter(node.left, node.right) || comparesEnter(node.right, node.left)) found.enter = true;
      } else if (node.type === "SwitchCase" && node.test) {
        if (comparesEnter(node.test, node.parent?.discriminant)) found.enter = true;
      } else if (node.type === "CallExpression" && memberPropertyName(unwrap(node.callee)) === "includes") {
        const list = unwrap(unwrap(node.callee).object);
        if (list?.type === "ArrayExpression" && list.elements.some((/** @type {AstNode} */ item) => ENTER_KEYS.has(staticString(item) ?? ""))) {
          found.enter = true;
        }
      } else if (node.type === "CallExpression" && unwrap(node.callee)?.type === "Identifier") {
        const helper = resolveFunction(context, node.callee);
        if (helper !== null && !seen.has(helper)) queue.push(helper);
      }
      return true;
    });
  }
  return found;
}

/** "Enter" against anything, or 13 against a keyCode/which/charCode read. @param {AstNode} value @param {AstNode} other */
function comparesEnter(value, other) {
  const key = staticString(value);
  if (key !== null) return ENTER_KEYS.has(key);
  if (numericLiteral(value) !== 13) return false;
  const field = memberPropertyName(unwrap(other));
  return field !== null && KEY_CODE_FIELDS.has(field);
}

export default rule;
