// Every selector GOAT documents for theme CSS (packages/shared themeCssHooks.ts) is still written by a component that
// ships. A rename fails here, before it breaks the themes people made.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { THEME_CSS_HOOKS } from "@goat2/shared/themeCssHooks";
import { THEME_COLOR_ROLES } from "@goat2/client/theme-palettes";
import { THEME_PROTECTED_PARTS } from "../lib/themeCssSelectors.ts";
import { findThemeCssProblem } from "../lib/themeCssSanitizer.ts";
import { studioRole } from "./studio/studioModel.ts";
import { expect, it } from "vitest";

const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const shared = resolve(web, "../../../packages/shared/src");
// Files that name a hook without drawing it, and what never ships.
const IGNORED = /\.(?:test|spec|test-helper|stories)\.|[\\/](?:test|test-fixtures|__tests__|fixture|fake-host|perf|i18n)[\\/]|TestHarness|AppHarness|themeCssHooks\.ts|themeCssSanitizer\.ts/;

function sources(dir: string, out: Array<{ readonly name: string; readonly text: string }> = []) {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) sources(path, out);
    else if (/\.tsx?$/.test(name) && !IGNORED.test(path)) out.push({ name: relative(web, path), text: readFileSync(path, "utf8") });
  }
  return out;
}

const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** What writes the hook in source: a JSX attribute, an object key, a hast property or a class name. */
function written(selector: string): RegExp {
  const [, className, attribute, value] = /^(?:\.([\w-]+)|\[([\w-]+)(?:="([^"]*)")?\])$/.exec(selector) ?? [];
  if (className) return new RegExp(`class(?:Name)?[^;]{0,400}["'\\s\`]${escape(className)}(?![\\w-])`);
  const camel = (attribute ?? "").replace(/-([a-z0-9])/g, (_, letter: string) => letter.toUpperCase());
  if (value === undefined) {
    return new RegExp(`(?:^|[\\s{,(])(?:"${escape(attribute ?? "")}"\\s*:|${escape(attribute ?? "")}(?=[\\s=/>])|${camel}(?=\\s*[:=]))`, "m");
  }
  return new RegExp(`${escape(attribute ?? "")}["']?\\s*[:=]\\s*\\{?[^;}]{0,60}["'\`]${escape(value)}["'\`]|${escape(attribute === "data-workspace-area" ? "workspaceAreaProps(" : "\0")}"${escape(value)}"|(?:slot|role)\\s*[:=]\\s*["']${escape(value)}["']`);
}

const files = [...sources(web), ...sources(shared)];

it.each(THEME_CSS_HOOKS.map((hook) => hook.selector))("%s is written by a shipped component", (selector) => {
  const pattern = written(selector);
  expect(files.filter((file) => pattern.test(file.text)).map((file) => file.name)).not.toEqual([]);
});

it.each(THEME_PROTECTED_PARTS)("the protected part %s is written by a shipped component", (selector) => {
  // The studio's own attribute is a constant (studio/inspector.ts).
  const pattern = selector === "[data-theme-studio]" ? /STUDIO_ATTRIBUTE = "data-theme-studio"/ : written(selector);
  expect(files.filter((file) => pattern.test(file.text)).map((file) => file.name)).not.toEqual([]);
});

it("notices a hook nobody writes", () => {
  for (const selector of ["[data-thread-itemz]", '[data-slot="sidebarz"]', ".chat-markdownz"]) {
    expect(files.some((file) => written(selector).test(file.text)), selector).toBe(false);
  }
});

it("documents each hook once, with a color role GOAT has, and accepts it in theme CSS", () => {
  const selectors = THEME_CSS_HOOKS.map((hook) => hook.selector);
  expect(new Set(selectors).size).toBe(selectors.length);
  for (const { selector, role } of THEME_CSS_HOOKS) {
    if (role) {
      expect(THEME_COLOR_ROLES as readonly string[]).toContain(role);
      expect(studioRole(role)).toBeTruthy();
    }
    expect(findThemeCssProblem(`${selector} { color: #123456 }`), selector).toBeNull();
  }
});
