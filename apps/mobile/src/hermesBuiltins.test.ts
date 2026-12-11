// @effect-diagnostics nodeBuiltinImport:off - scans real source files on disk.
// The phone runs Hermes, which has no ES2023 change-array-by-copy methods. Node and the test runner do, so a call
// such as `shells.toSorted(...)` passes every unit test and then throws "undefined is not a function" on the phone:
// TestFlight 1.0.0 (29948849) crashed the + sheet that way (NewChatOrTerminalSheet). This guard reads every source
// root Metro bundles into the app and refuses those calls.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { expect, it } from "vite-plus/test";

const WORKSPACE_ROOT = NodePath.resolve(__dirname, "../../..");
/** Source roots of the app and the workspace packages it bundles (apps/mobile/package.json workspace deps). */
const BUNDLED_ROOTS = [
  "apps/mobile/src",
  "apps/mobile/modules",
  "packages/goat2-client/src",
  "packages/v1/client-runtime/src",
  "packages/v1/contracts/src",
  "packages/v1/shared/src",
  "packages/bot-face/src",
];
/** Array methods Hermes lacks; each has a copy-then-mutate spelling that runs everywhere. */
const MISSING_ON_HERMES = /(?:\?\.|\.)\s*(toSorted|toReversed|toSpliced)\s*\(|\[\s*["'`](toSorted|toReversed|toSpliced)["'`]\s*\]/g;

function isBundledSource(path: string): boolean {
  if (!/\.(ts|tsx|js|mjs)$/.test(path) || /\.d\.ts$/.test(path)) return false;
  if (/\.(test|spec|test-support)\.(ts|tsx)$/.test(path)) return false;
  return !/[\\/](node_modules|__tests__|server|testing|test|go)[\\/]/.test(path);
}

function* sourceFiles(dir: string): Generator<string> {
  if (!NodeFS.existsSync(dir)) return;
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    const path = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) yield* sourceFiles(path);
    else if (isBundledSource(path)) yield path;
  }
}

function findHermesMissingCalls(roots: ReadonlyArray<string>): string[] {
  const found: string[] = [];
  for (const root of roots) {
    for (const file of sourceFiles(NodePath.join(WORKSPACE_ROOT, root))) {
      // The whole file at once, comments blanked (newlines kept for line numbers), so a call split across lines
      // (`list\n  .toSorted(`) or written as `list["toSorted"](` is still found.
      const source = NodeFS.readFileSync(file, "utf8");
      const code = source.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (comment) => comment.replace(/[^\n]/g, " "));
      for (const match of code.matchAll(MISSING_ON_HERMES)) {
        const line = code.slice(0, match.index).split("\n").length;
        found.push(NodePath.relative(WORKSPACE_ROOT, file) + ":" + String(line) + ": " + (match[1] ?? match[2]));
      }
    }
  }
  return found;
}

it("bundled app code never calls array methods Hermes does not have", () => {
  expect(findHermesMissingCalls(BUNDLED_ROOTS)).toEqual([]);
});

it("the guard sees the roots it claims to scan", () => {
  for (const root of BUNDLED_ROOTS.filter((root) => root !== "apps/mobile/modules")) {
    expect(NodeFS.existsSync(NodePath.join(WORKSPACE_ROOT, root)), root).toBe(true);
  }
});
