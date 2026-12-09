// themeCssErrors.ts: the resource refusal check against GOAT 1's isThemeCssResourceError, over the errors the v1
// sanitizer really throws and look-alike values.
import { ThemeCssResourceError, isThemeCssResourceError as v1IsThemeCssResourceError } from "../../../../../../packages/v1/shared/src/themeCssErrors.ts";
import { sanitizeThemeCss } from "../../../../../../packages/v1/shared/src/themeCssSanitizer.ts";
import { describe, expect, it } from "vitest";
import { isThemeCssResourceError } from "./themeCssErrors";

function sanitizerError(css: string): unknown {
  try {
    sanitizeThemeCss(css);
  } catch (error) {
    return error;
  }
  throw new Error(`sanitizer accepted ${css}`);
}

const named = (name: string) => Object.assign(new Error("x"), { name });

class RenamedError extends Error {
  override readonly name = "ThemeCssResourceError";
}

const cases: ReadonlyArray<readonly [string, unknown, boolean]> = [
  ["a ThemeCssResourceError", new ThemeCssResourceError(), true],
  ["the sanitizer's backslash refusal", sanitizerError(":root { --app-theme-canvas: \\31 23; }"), true],
  ["the sanitizer's url() refusal", sanitizerError('[data-slot="sidebar"] { background: url(x.png); }'), true],
  ["the sanitizer's @import refusal", sanitizerError('@import "x.css";'), true],
  ["the sanitizer's unsupported selector refusal", sanitizerError("body { color: red; }"), false],
  ["the sanitizer's parse error", sanitizerError("[data-slot= {"), false],
  ["an Error renamed to ThemeCssResourceError", named("ThemeCssResourceError"), true],
  ["a subclass named ThemeCssResourceError", new RenamedError(), true],
  ["an Error with another name", named("themecssresourceerror"), false],
  ["a plain Error with the same message", new Error(new ThemeCssResourceError().message), false],
  ["a TypeError", new TypeError("ThemeCssResourceError"), false],
  ["a plain object with the name", { name: "ThemeCssResourceError" }, false],
  ["the name as a string", "ThemeCssResourceError", false],
  ["null", null, false],
  ["undefined", undefined, false],
];

describe("isThemeCssResourceError", () => {
  it.each(cases)("classifies %s", (_label, value, expected) => {
    expect(isThemeCssResourceError(value)).toBe(expected);
  });

  it.each(cases)("matches GOAT 1 for %s", (_label, value) => {
    expect(isThemeCssResourceError(value)).toBe(v1IsThemeCssResourceError(value));
  });
});
