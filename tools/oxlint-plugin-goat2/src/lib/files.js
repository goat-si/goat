// @ts-check
// File and option helpers for the goat2 rules.
//
// Oxlint gives a rule the platform path of the linted file (backslashes on Windows) and the directory the lint runs
// from. The rules compare a forward-slash path relative to that directory, so a rule behaves the same on Windows and
// POSIX, and a scoped rule ("apps/mobile/src/") never matches a folder above the repository.

/** @typedef {import("@oxlint/plugins").Context} RuleContext */

const WINDOWS_DRIVE = /^[A-Za-z]:\//;
const TEST_DIRECTORY = /(?:^|\/)(?:__tests__|__mocks__|__fixtures__|e2e|testing|tests?|fixtures)\//;
const TEST_FILE = /(?:[._-](?:test|spec|testkit|test-utils|testHarness|stories)|Test(?:Harness|Fixtures|Support|Utils|kit))\.[cm]?[jt]sx?$/;
const JSX_FILE = /\.[cm]?[jt]sx$/;

/** @param {string} path */
export function toPosixPath(path) {
  return path.replace(/\\/g, "/");
}

/**
 * The linted file's forward-slash path, relative to the lint's working directory when the file is inside it,
 * otherwise the whole path. Windows paths compare without case (c:/ and C:/ name the same drive).
 * @param {string} filename @param {string | undefined} cwd
 */
export function relativeLintPath(filename, cwd) {
  const file = toPosixPath(filename);
  const base = toPosixPath(cwd ?? "").replace(/\/+$/, "");
  if (base === "" || file.length <= base.length + 1 || file[base.length] !== "/") return file;
  const head = file.slice(0, base.length);
  const same = WINDOWS_DRIVE.test(base) ? head.toLowerCase() === base.toLowerCase() : head === base;
  return same ? file.slice(base.length + 1) : file;
}

/** @param {RuleContext} context */
export function lintedPath(context) {
  return relativeLintPath(context.filename, context.cwd);
}

/**
 * Whether a forward-slash path lies under one of the directory prefixes (repository-relative, such as
 * "apps/mobile/src/"). A prefix matches at the start of the path or right after a "/", so it also matches a file
 * outside the lint's directory, but never "otherapps/mobile/src/".
 * @param {string} path @param {readonly string[]} prefixes
 */
export function isUnderPrefix(path, prefixes) {
  const target = toPosixPath(path);
  for (const raw of prefixes) {
    const prefix = toPosixPath(raw).replace(/^(?:\.\/|\/)+/, "");
    if (prefix === "") continue;
    if (target.startsWith(prefix) || target.includes(`/${prefix}`)) return true;
  }
  return false;
}

/** Tests, test harnesses, fixtures and stories: code that never ships in an app. @param {string} path */
export function isTestPath(path) {
  const target = toPosixPath(path);
  return TEST_DIRECTORY.test(target) || TEST_FILE.test(target);
}

/** @param {string} path */
export function isJsxPath(path) {
  return JSX_FILE.test(path);
}

/**
 * The rule's options: its defaults with the first options object from the config laid over them.
 * @template {object} T @param {RuleContext} context @param {T} defaults @returns {T}
 */
export function ruleOptions(context, defaults) {
  const given = context.options[0];
  if (given === null || given === undefined || typeof given !== "object" || Array.isArray(given)) return defaults;
  return { ...defaults, ...given };
}

/** Whether the rule leaves this file alone: a test file while the rule's checkTests option is off. @param {string} path @param {{ checkTests?: boolean }} options */
export function skipsTests(path, options) {
  return options.checkTests !== true && isTestPath(path);
}

/** JSON schema fragment for a list of strings. */
export const STRING_LIST = Object.freeze({ type: "array", items: { type: "string" } });
