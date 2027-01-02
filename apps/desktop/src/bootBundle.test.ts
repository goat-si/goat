import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { Script } from "node:vm";
import { bootChunk, bundleMain, bundlePreloads } from "../scripts/bundle-main.ts";

// SB-02 (P4-A2) budget for the desktop boot chunk: dist/main.js and every chunk it imports statically, which Electron
// loads and evaluates before main.ts's first line and before the ready event. It bundles in memory with the same
// rolldown config as the build (scripts/bundle-main.ts), so a subsystem that re-enters main.ts's static imports fails
// here even when the source graph check in startupImportGraph.test.ts is fooled (a re-export, a shared helper module).
const BOOT_BUDGET_BYTES = 200_000;

describe("desktop boot bundle", async () => {
  const output = await bundleMain(false);
  const boot = bootChunk(output);

  it("keeps the boot chunk within its budget", () => {
    assert.ok(boot.modules.has("main.ts"), "the boot chunk lost main.ts");
    assert.ok(
      boot.bytes <= BOOT_BUDGET_BYTES,
      "boot chunk " + boot.files.join(", ") + " is " + boot.bytes + " bytes, over the " + BOOT_BUDGET_BYTES + " byte budget",
    );
  });

  it("keeps the data folder's credential path guard and its startup error in the boot chunk", () => {
    // main.ts runs it before it creates the data folder, so it can wait for no other chunk and no package. The same goes for
    // the startup error a refused or unusable folder leads to (#5639).
    for (const guard of ["app/desktopDataDir.ts", "app/sensitivePath.ts", "app/startupDiagnostics.ts", "app/fatalStartupDialog.ts"]) {
      assert.ok(boot.modules.has(guard), guard + " is not in the boot chunk");
    }
  });

  it("carries the page scripts itself: the app ships no copy to read from disk", () => {
    for (const item of output.output) if (item.type === "chunk") assert.doesNotMatch(item.code, /page-scripts\//u, item.fileName);
  });

  it("imports @goat2/secret-redaction as a package and never inlines it", () => {
    // dist/node_modules/@goat2/secret-redaction is the copy the app ships (scripts/emit-secret-redaction.ts).
    const chunks = output.output.filter((item) => item.type === "chunk");
    assert.ok(chunks.some((chunk) => /\bfrom\s*["']@goat2\/secret-redaction["']/u.test(chunk.code)), "no chunk imports @goat2/secret-redaction");
    for (const chunk of chunks) {
      assert.ok(!chunk.moduleIds.some((id) => id.includes("packages/secret-redaction")), chunk.fileName + " inlines @goat2/secret-redaction");
    }
  });
});

describe("desktop preload bundles", async () => {
  const preloads = await bundlePreloads(false);

  it("builds the five preloads at the paths from which they are loaded", () => {
    assert.deepEqual(preloads.map(([file]) => file), ["preload.cjs", "mac-permission-preload.cjs", "preview/guestPreload.cjs", "preview/popupPreload.cjs", "appPages/appPagePreload.cjs"]);
  });

  it("parses each preload as Electron runs a sandboxed preload: the body of a function with these parameters", () => {
    // A top-level declaration named like one of them would be a SyntaxError and the window would never load.
    const parameters = "exports, require, module, __filename, __dirname, process, global, Buffer, setImmediate, clearImmediate";
    for (const [file, code] of preloads) {
      assert.ok(code.startsWith('"use strict";'), file + " lost strict mode");
      assert.doesNotThrow(() => new Script("(function (" + parameters + ") {\n" + code + "\n})", { filename: file }), file);
      const requires = [...code.matchAll(/\brequire\(\s*["']([^"']+)["']\s*\)/gu)].map((match) => match[1]);
      assert.deepEqual([...new Set(requires)], ["electron"], file + " requires more than electron");
    }
  });
});
