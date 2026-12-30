import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it, type TestContext } from "node:test";

import type { DataDirProblem } from "./dataDirBootstrap.ts";
import { failStartupOnDataDir, helpMenuActions, startCrashReports, type StartupElectron } from "./startupDiagnostics.ts";

const problem: DataDirProblem = { kind: "unwritable", path: "/Volumes/ro/goat", code: "EACCES", message: "EACCES: permission denied, mkdir '/Volumes/ro/goat/logs'" };
const flush = () => new Promise<void>((resolve) => setImmediate(resolve));
const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});
function scratch(): string {
  const dir = mkdtempSync(join(tmpdir(), "goat2-startup-diag-"));
  dirs.push(dir);
  return dir;
}

function fakeElectron(t: TestContext, whenReady: () => Promise<unknown>, answer: number | Error = 0) {
  const exits: number[] = [];
  const shown: Array<{ title: string; message: string; detail: string; buttons: string[] }> = [];
  const copied: string[] = [];
  const stderr: string[] = [];
  t.mock.method(process.stderr, "write", (chunk: string | Uint8Array) => {
    stderr.push(String(chunk));
    return true;
  });
  const electron: StartupElectron = {
    app: { exit: (code?: number) => void exits.push(code ?? 0), whenReady: whenReady as StartupElectron["app"]["whenReady"] },
    dialog: {
      showMessageBoxSync: ((options: { title: string; message: string; detail: string; buttons: string[] }) => {
        shown.push(options);
        if (answer instanceof Error) throw answer;
        return answer;
      }) as StartupElectron["dialog"]["showMessageBoxSync"],
    },
    clipboard: { writeText: async (text: string) => void copied.push(text) },
  };
  return { electron, exits, shown, copied, stderr };
}

describe("an unusable data folder at startup (#5639)", () => {
  it("exits 78 after 30 s when ready never comes", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const run = fakeElectron(t, () => new Promise(() => undefined));
    failStartupOnDataDir(problem, run.electron, "GOAT 2");
    await flush();
    t.mock.timers.tick(29_999);
    assert.deepEqual(run.exits, []);
    t.mock.timers.tick(1);
    assert.deepEqual(run.exits, [78]);
    assert.deepEqual(run.shown, []);
  });
});

describe("local crash reports (#5631)", () => {
  it("are not started on a run whose data folder cannot be used", () => {
    const calls: string[] = [];
    const result = startCrashReports({ app: { setPath: (name) => void calls.push("setPath:" + name) }, crashReporter: { start: () => void calls.push("start") } }, "/nowhere", false);
    assert.deepEqual(calls, []);
    assert.equal(result.dir, null);
  });

  it("go to <data dir>/crashes and are never uploaded", () => {
    const dataDir = scratch();
    const calls: unknown[] = [];
    const result = startCrashReports({
      app: { setPath: (name, path) => void calls.push([name, path]) },
      crashReporter: { start: (options) => void calls.push(options) },
    }, dataDir, true);
    assert.equal(result.dir, join(dataDir, "crashes"));
    assert.deepEqual(calls, [["crashDumps", join(dataDir, "crashes")], { uploadToServer: false, compress: true }]);
    assert.deepEqual(readdirSync(dataDir), ["crashes"]);
  });
});

describe("Help menu actions (#5631)", () => {
  const token = "ab".repeat(32);
  function actions(dataDir: string, opened: string[], copied: string[], boxes: unknown[], logged: string[] = [], clipboardFails = false) {
    return helpMenuActions({
      shell: { openPath: async (path) => (opened.push(path), "") },
      clipboard: {
        writeText: async (text) => {
          if (clipboardFails) throw new Error("clipboard busy");
          copied.push(text);
        },
      },
      dialog: { showMessageBox: (async (...args: unknown[]) => (boxes.push(args), { response: 0, checkboxChecked: false })) as never },
      log: (line) => void logged.push(line),
      dataDir,
      logsDir: join(dataDir, "logs"),
      crashDir: null,
      window: () => undefined,
      run: () => ({
        displayName: "GOAT 2",
        versionLabel: "2.0.0",
        channel: "dev",
        commit: "abc1234",
        host: { phase: "ready", announce: { wsUrl: "ws://127.0.0.1:47823/ws" }, token },
      }),
    });
  }

  it("Copy Diagnostics reports the endpoint's status and the log tail, never the host token", async () => {
    const dataDir = scratch();
    mkdirSync(join(dataDir, "logs"));
    writeFileSync(join(dataDir, "logs", "desktop.log"), "2026-12-13T00:00:00.000Z host ready\n");
    const copied: string[] = [];
    const boxes: unknown[] = [];
    await actions(dataDir, [], copied, boxes).copyDiagnostics();
    assert.equal(copied.length, 1);
    assert.ok(!copied[0]!.includes(token), "the endpoint token is not in the report");
    assert.ok(!copied[0]!.includes("47823"), "the endpoint address is not in the report");
    assert.match(copied[0]!, /ready/);
    assert.match(copied[0]!, /host ready/);
    assert.equal(boxes.length, 1, "a confirmation says it was copied");
  });
});
