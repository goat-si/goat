import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

// Startup contract for the desktop main process (docs/design/devlog/2026-12-08-desktop-preload-startup-opt.md).
// Every module main.ts reaches through static imports is loaded before its first line runs and before Electron's
// ready event, so the modules that only serve a later request stay behind import(). The IPC handlers and bridges stay
// registered while main.ts evaluates, before any window can exist, so no renderer can invoke an unregistered channel.

const SRC = dirname(fileURLToPath(import.meta.url));
const MAIN = resolve(SRC, "main.ts");
// import/export ... from "x" and bare import "x"; import type / export type load nothing at runtime.
const STATIC_IMPORT = /^[ \t]*(?:import|export)\b(?![ \t]+type\b)(?:[^;"'`]*?\bfrom[ \t]*)?["']([^"']+)["']/gmu;

function staticGraph(entry: string): Set<string> {
  const seen = new Set<string>();
  const pending = [entry];
  while (pending.length > 0) {
    const file = pending.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    for (const match of readFileSync(file, "utf8").matchAll(STATIC_IMPORT)) {
      const specifier = match[1]!;
      if (specifier.startsWith(".")) pending.push(resolve(dirname(file), specifier));
    }
  }
  return seen;
}

const graph = staticGraph(MAIN);
const reachable = (path: string) => graph.has(resolve(SRC, path));

describe("desktop startup import graph", () => {
  it("walks main.ts's real import graph", () => {
    assert.ok(graph.size > 100, `expected the full main.ts graph, walked ${graph.size} modules`);
    assert.ok(reachable("screen/ScreenRelay.ts"));
    assert.ok(reachable("passkeys/PasskeyBridgeServer.ts"));
    assert.ok(reachable("updates/desktopUpdateBackend.ts"));
  });

  it("keeps request-time modules out of startup", () => {
    for (const deferred of [
      "screen/ScreenTabOps.ts",
      "screen/ScreenTabVerify.ts",
      "screen/ScreenTabExtras.ts",
      "passkeys/policy.ts",
      "passkeys/publicSuffixList.generated.ts",
      "updates/applyVerifiedUpdate.ts",
    ]) {
      assert.equal(reachable(deferred), false, `${deferred} is statically imported at startup again`);
    }
  });

  it("keeps the IPC and bridge modules in startup", () => {
    for (const eager of [
      "ipcChannels.ts",
      "updates/DesktopUpdaterIpc.ts",
      "preview/ipc.ts",
      "passkeys/DesktopPasskeyIpc.ts",
      "snapShot/ipc.ts",
    ]) {
      assert.ok(reachable(eager), `${eager} must load with main.ts`);
    }
  });
});

describe("desktop IPC registration order", () => {
  const lines = readFileSync(MAIN, "utf8").split("\n");

  it("registers every main-process IPC handler while main.ts evaluates", () => {
    const registrations = lines.filter((line) => /\bipcMain\.(?:handle|handleOnce|on|once)\(/u.test(line));
    assert.ok(registrations.length > 20);
    for (const line of registrations) {
      assert.match(line, /^ipcMain\./u, `IPC registered outside main.ts's top level: ${line.trim()}`);
    }
  });

  it("installs the IPC bridges at main.ts's top level", () => {
    for (const installer of [
      "createDesktopUpdaterBackend",
      "installMacSnapShotIpc",
      "installDesktopPasskeyIpc",
      "installPreviewIpc",
      "installPreviewEventForwarding",
    ]) {
      const calls = lines.filter((line) => line.includes(`${installer}(`) && !/^import\b/u.test(line));
      assert.ok(calls.length > 0, `${installer} is not called in main.ts`);
      for (const line of calls) {
        assert.match(line, new RegExp(`^(?:const \\w+ = )?${installer}\\(`, "u"), `${installer} moved off the top level: ${line.trim()}`);
      }
    }
  });

  it("evaluates synchronously and creates windows only after ready", () => {
    assert.equal(lines.filter((line) => /^(?:await\b|const \w+ = await\b)/u.test(line)).length, 0, "top-level await in main.ts");
    const windowCalls = lines.filter((line) => /\bcreateWindow\(\)/u.test(line) && !/^function createWindow/u.test(line));
    assert.ok(windowCalls.length > 0);
    for (const line of windowCalls) assert.match(line, /^\s+/u, `createWindow() called at top level: ${line.trim()}`);
  });
});
