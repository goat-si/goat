// @ts-check
// Shared RuleTester setup. node:test drives the cases, every case parses as an ES module (like the repository's
// sources, so top-level await works), and every case's filename resolves against one fixed directory, so the
// path-scoped rules see the same repository-relative path on Windows and POSIX.

import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { RuleTester } from "oxlint/plugins-dev";

RuleTester.describe = describe;
RuleTester.it = /** @type {any} */ (it);

/** The directory the rule tests lint from: relative case filenames resolve under it. */
export const LINT_ROOT = fileURLToPath(new URL("..", import.meta.url));

export function ruleTester() {
  return new RuleTester({ cwd: LINT_ROOT, languageOptions: { sourceType: "module" } });
}

/** Joins source lines into one fixture. @param {string[]} lines */
export function code(...lines) {
  return lines.join("\n");
}
