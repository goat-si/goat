// The client half of the theme CSS guard. The host keeps the same rules (goat2-host-kit appearance_sanitizer): nothing may
// load from outside, and no property may hide, move or cover the interface. Rules are scoped to the theme root and each
// must name a documented hook (packages/shared themeCssHooks.ts), so a theme never reaches the recovery bar or a dialog
// GOAT protects.
import { generate, lexer, parse, walk, type CssNode, type Declaration, type Selector } from "css-tree";
import { THEME_CSS_MAX_LENGTH } from "@goat2/contracts";
import { THEME_CSS_SELECTORS } from "./themeCssSelectors.ts";
import { THEME_COLOR_ROLES } from "./themePalettes.ts";
import { ThemeCssResourceError } from "@goat2/client/theme-css-errors";
import { contrastRatio, parseColorToRgba } from "./cssColorParse.ts";

export { THEME_CSS_MAX_LENGTH };

export type ThemeCssProblemCode = "size" | "syntax" | "resource" | "rule" | "selector" | "hidden" | "property" | "value";

export interface ThemeCssProblem {
  readonly code: ThemeCssProblemCode;
  /** The selector, property or function at fault, as written. */
  readonly detail: string;
  readonly line: number;
  readonly column: number;
}

class ThemeCssProblemError extends Error {
  readonly problem: ThemeCssProblem;
  constructor(problem: ThemeCssProblem) {
    super(`Theme CSS: ${problem.code} ${problem.detail}`);
    this.problem = problem;
  }
}

const SCOPE = "[data-goat-theme-root]";
const words = (text: string) => new Set(text.split(/\s+/).filter(Boolean));

// Selectors earlier themes use that GOAT no longer documents.
const LEGACY_HOOKS = ["[data-user-message-bubble]"];
const HOOK_NODES = [...THEME_CSS_SELECTORS, ...LEGACY_HOOKS].map((selector) => {
  const match = /^(?:\.(.+)|\[([\w-]+)(?:="([^"]*)")?\])$/.exec(selector);
  return { className: match?.[1], attribute: match?.[2], value: match?.[3] };
});
const REFUSED_SELECTOR =
  /approv|permis|secur|handoff|decis|protected-ui|data-(?:secret|token|auth|password|cookie)|appearance-guard|theme-studio|\[\s*(?:value|href|src|role)\b/i;
const REFUSED_ELEMENTS = words(
  "html body script style iframe webview object embed link meta base form noscript template applet frame frameset",
);

const PROPERTIES = words(`color background background-color background-image background-size background-position
  background-repeat accent-color caret-color fill stroke color-scheme border border-color border-top-color
  border-right-color border-bottom-color border-left-color border-width border-style border-radius outline outline-color
  outline-style outline-width box-shadow text-shadow font-family font-weight font-style letter-spacing line-height
  text-decoration-color`);
// Named apart from an unknown property, so the editor can say why.
const HIDING_PROPERTY =
  /^(?:-\w+-)?(?:display|visibility|content|content-visibility|opacity|pointer-events|position|inset.*|top|right|bottom|left|z-index|transform.*|scale|translate|rotate|zoom|filter|backdrop-filter|clip.*|mask.*|(?:min-|max-)?(?:width|height|inline-size|block-size)|margin.*|padding.*|font-size|text-indent|overflow.*|isolation|mix-blend-mode|user-select|cursor|appearance|all|contain|animation.*|transition.*)$/;
const COLOR_FUNCTIONS = words("rgb rgba hsl hsla hwb lab lch oklab oklch color color-mix");
const FUNCTIONS = new Set([
  ...COLOR_FUNCTIONS,
  ...words("var linear-gradient radial-gradient conic-gradient repeating-linear-gradient repeating-radial-gradient"),
]);
const RESOURCE_FUNCTIONS = words("url image-set -webkit-image-set image cross-fade -webkit-cross-fade element -moz-element src");
const MEDIA_WORDS = words(`screen all and not only or prefers-color-scheme prefers-reduced-motion prefers-contrast dark light
  reduce no-preference more less high custom forced-colors active none min-width max-width min-height max-height hover
  pointer fine coarse`);
const COLOR_VARIABLES = new Set(
  THEME_COLOR_ROLES.map((role) => `--app-theme-${role.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`)}`),
);
const MAX_DEPTH = 4;
// Text, icons and their strokes must be seen, so their color has to be one the guard can read, or a color GOAT defines.
const INK = words("color fill stroke");
const INK_VARIABLE = /^--(?:app-theme-[\w-]+|fg-[\w-]+|signal-[\w-]+|(?:[\w-]+-)?foreground|accent|primary|ring|theme-mark-[\w-]+)$/;
const MIN_INK_ALPHA = 0.2;
const MIN_RULE_CONTRAST = 3;

function fail(code: ThemeCssProblemCode, node: CssNode | null, detail = node ? generate(node) : ""): never {
  const start = node?.loc?.start;
  const problem = { code, detail: detail.slice(0, 120), line: start?.line ?? 1, column: start?.column ?? 1 };
  if (code !== "resource") throw new ThemeCssProblemError(problem);
  throw Object.assign(new ThemeCssResourceError(), { problem });
}

function isAllowedUrl(value: string): boolean {
  return value.startsWith("#") || /^data:image\/(?:png|jpeg|webp|gif|svg\+xml)[;,]/i.test(value);
}

/** The selector under the theme root. It has to name a documented hook outside any :not() or :is(). */
function scopedSelector(selector: Selector): string {
  const text = generate(selector);
  if (REFUSED_SELECTOR.test(text)) fail("selector", selector);
  let named = false;
  walk(selector, (node) => {
    if (node.type === "NestingSelector") fail("selector", selector);
    if (node.type === "TypeSelector" && (node.name.includes("|") || REFUSED_ELEMENTS.has(node.name.toLowerCase())))
      fail("selector", selector);
  });
  selector.children.forEach((node) => {
    if (node.type === "ClassSelector") named ||= HOOK_NODES.some((hook) => hook.className === node.name);
    if (node.type === "AttributeSelector") {
      const value = node.value?.type === "String" ? node.value.value : node.value?.name;
      named ||= HOOK_NODES.some(
        (hook) =>
          hook.attribute === node.name.name && (hook.value === undefined || (node.matcher === "=" && hook.value === value)),
      );
    }
  });
  if (!named) fail("selector", selector);
  if (text.startsWith(SCOPE)) return text;
  // The mode is a class of the theme root itself.
  const mode = /^(?::root)?(\.(?:dark|light))(?=[\s>])/.exec(text);
  if (mode) return SCOPE + text.slice(text.indexOf(mode[1] ?? ""));
  return `${SCOPE} ${text}`;
}

/** Whether a text or icon color is certain to be visible: read in full, or mixed only from colors that are. */
function isVisibleInk(node: CssNode): boolean {
  if (node.type === "Function" && node.name.toLowerCase() === "var") {
    const name = node.children.first;
    return node.children.size === 1 && name?.type === "Identifier" && INK_VARIABLE.test(name.name);
  }
  if (node.type === "Function" && node.name.toLowerCase() === "color-mix") {
    const parts = node.children.toArray();
    const from = parts.findIndex((part) => part.type === "Operator" && part.value === ",");
    const mixed = parts.slice(from + 1).filter((part) => part.type !== "Operator");
    // Two percentages may add up to less than 100, which makes the mix translucent.
    const shares = mixed.filter((part) => part.type === "Percentage");
    const colors = mixed.filter((part) => part.type !== "Percentage");
    return from > 0 && shares.length < 2 && colors.length === 2 && colors.every(isVisibleInk);
  }
  const text = generate(node).toLowerCase();
  const color = parseColorToRgba(text);
  if (color) return color.a >= MIN_INK_ALPHA;
  return node.type === "Identifier" && text !== "transparent" && text !== "none" && lexer.match("<color>", text).error === null;
}

/** A rule that sets text and its background together has to keep the text readable. */
function checkRuleContrast(declarations: readonly CssNode[]): void {
  const colorOf = (...names: string[]) => {
    const found = declarations.findLast((node) => node.type === "Declaration" && names.includes(node.property.toLowerCase()));
    return found?.type === "Declaration" ? { found, color: parseColorToRgba(generate(found.value)) } : null;
  };
  const text = colorOf("color");
  const fill = colorOf("background-color", "background");
  if (text?.color && fill?.color && fill.color.a >= 0.5 && contrastRatio(text.color, fill.color) < MIN_RULE_CONTRAST)
    fail("hidden", text.found);
}

const LENGTH_LIMITS: Readonly<Record<string, readonly [min: number, max: number]>> = {
  outline: [0, 16],
  "outline-width": [0, 16],
  border: [0, 16],
  "border-width": [0, 16],
  "box-shadow": [-32, 32],
  "text-shadow": [-32, 32],
  "letter-spacing": [-1, 8],
};
const PIXELS: Readonly<Record<string, number>> = { px: 1, em: 16, rem: 16, pt: 4 / 3 };

function checkValue(declaration: Declaration, colorsOnly: boolean): void {
  const { property, value } = declaration;
  const name = property.toLowerCase();
  if (value.type !== "Value") fail("value", declaration);
  let functionDepth = 0;
  walk(value, {
    enter(node: CssNode) {
      if (node.type === "Url" && !(name.startsWith("background") && !colorsOnly && isAllowedUrl(node.value)))
        fail("resource", node);
      if (node.type === "String" && name !== "font-family") fail("resource", node);
      if (node.type === "Raw") fail("value", node);
      if (node.type === "Function") {
        functionDepth += 1;
        const called = node.name.toLowerCase();
        if (RESOURCE_FUNCTIONS.has(called)) fail("resource", node);
        if (!(colorsOnly ? COLOR_FUNCTIONS : FUNCTIONS).has(called)) fail("value", node);
      }
      const limit = LENGTH_LIMITS[name];
      if (limit && functionDepth === 0 && node.type === "Dimension") {
        const pixels = Number(node.value) * (PIXELS[node.unit.toLowerCase()] ?? Number.NaN);
        if (!(pixels >= limit[0] && pixels <= limit[1])) fail("hidden", node, `${name}: ${generate(node)}`);
      }
    },
    leave(node: CssNode) {
      if (node.type === "Function") functionDepth -= 1;
    },
  });
  const text = generate(value);
  if (INK.has(name)) {
    const inherits = ["inherit", "currentcolor", "unset", "revert", "revert-layer"].includes(text.toLowerCase());
    const [only, ...more] = value.children.toArray();
    if (!inherits && (more.length > 0 || !only || !isVisibleInk(only))) fail("hidden", declaration);
  }
  if (name === "line-height" && !/^(?:normal|(?:[12](?:\.\d+)?|3)|(?:1[2-9]|[2-5]\d|6[0-4])px|var\(.+\))$/.test(text))
    fail("hidden", declaration);
  const matched = lexer.matchProperty(colorsOnly ? "color" : name, value);
  // A value with var() is only known on the page.
  if (matched.error && !(text.includes("var(") && !colorsOnly)) fail("value", declaration);
}

function checkedDeclaration(node: CssNode, colorsOnly: boolean): string {
  if (node.type !== "Declaration") fail("syntax", node);
  const name = node.property.toLowerCase();
  // What loads something is named first, whatever property it sits on.
  walk(node.value, (part) => {
    if (part.type === "Function" && RESOURCE_FUNCTIONS.has(part.name.toLowerCase())) fail("resource", part);
    if (part.type === "Url" && !isAllowedUrl(part.value)) fail("resource", part);
  });
  if (colorsOnly) {
    if (!COLOR_VARIABLES.has(node.property)) fail("property", node, node.property);
  } else {
    if (HIDING_PROPERTY.test(name)) fail("hidden", node, name);
    if (!PROPERTIES.has(name)) fail("property", node, name);
  }
  checkValue(node, colorsOnly);
  return generate(node);
}

function checkedRules(parent: CssNode, depth: number): string[] {
  const rules: string[] = [];
  if (depth > MAX_DEPTH || !("children" in parent) || !parent.children) return fail("rule", parent);
  (parent.children as { forEach(visit: (node: CssNode) => void): void }).forEach((rule) => {
    if (rule.type === "Atrule") {
      const name = rule.name.toLowerCase();
      if (["import", "font-face", "namespace"].includes(name)) fail("resource", rule, `@${name}`);
      if ((name !== "media" && name !== "supports") || !rule.block || !rule.prelude) fail("rule", rule, `@${name}`);
      const condition = generate(rule.prelude);
      if (name === "media") {
        const unknown = condition.toLowerCase().split(/[^a-z0-9-]+/).find((word) => word && !/^\d/.test(word) && !MEDIA_WORDS.has(word));
        if (unknown) fail("rule", rule, `@media ${unknown}`);
      } else if (/(?:url|image-set|src|image|cross-fade|element)\s*\(/i.test(condition)) fail("resource", rule, condition);
      rules.push(`@${name} ${condition}{${checkedRules(rule.block, depth + 1).join("\n")}}`);
      return;
    }
    if (rule.type !== "Rule" || rule.prelude.type !== "SelectorList") fail("syntax", rule);
    const list = rule.prelude.children.toArray();
    const root = list.some((selector) => [":root", SCOPE].includes(generate(selector)));
    if (root && list.length > 1) fail("selector", rule.prelude);
    const selectors = root ? SCOPE : list.map((selector) => scopedSelector(selector as Selector)).join(",");
    const block = rule.block.children.toArray();
    const declarations = block.map((node) => checkedDeclaration(node, root));
    checkRuleContrast(block);
    rules.push(`${selectors}{${declarations.join(";")}}`);
  });
  return rules;
}

/** The stylesheet to show, scoped to the theme root. Throws on the first thing the guard refuses. */
export function sanitizeThemeCss(css: string): string {
  if (new TextEncoder().encode(css).length > THEME_CSS_MAX_LENGTH) fail("size", null);
  const escape = css.indexOf("\\");
  if (escape >= 0) {
    const before = css.slice(0, escape).split("\n");
    const problem = { code: "resource", detail: "\\", line: before.length, column: (before.at(-1) ?? "").length + 1 } as const;
    throw Object.assign(new ThemeCssResourceError(), { problem });
  }
  const ast = parse(css, {
    positions: true,
    parseCustomProperty: true,
    onParseError: (error) => {
      const { line, column } = error as { line?: number; column?: number };
      throw new ThemeCssProblemError({ code: "syntax", detail: error.message, line: line ?? 1, column: column ?? 1 });
    },
  });
  return checkedRules(ast, 0).join("\n");
}

/** What the guard refuses first, with its place in the text. Null when the whole stylesheet is accepted. */
export function findThemeCssProblem(css: string): ThemeCssProblem | null {
  try {
    sanitizeThemeCss(css);
    return null;
  } catch (error) {
    const problem = (error as { problem?: ThemeCssProblem }).problem;
    return problem ?? { code: "syntax", detail: error instanceof Error ? error.message : "", line: 1, column: 1 };
  }
}
