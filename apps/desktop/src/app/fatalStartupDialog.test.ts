import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { FATAL_COPY_WAIT_MS, showFatalStartupError, type FatalStartupDialogDeps } from "./fatalStartupDialog.ts";

const error = { title: "GOAT 2", message: "GOAT can't write to its data folder", detail: "/data\n\nFix it.\n\nEACCES", quitLabel: "Quit", copyLabel: "Copy Details", exitCode: 78 };
const flush = () => new Promise<void>((resolve) => setImmediate(resolve));

function deps(answer: number | Error, copy: (text: string) => void | Promise<void> = () => undefined) {
  const calls: string[] = [];
  const shown: unknown[] = [];
  const d: FatalStartupDialogDeps = {
    showMessageBoxSync: (options) => {
      shown.push(options);
      if (answer instanceof Error) throw answer;
      return answer;
    },
    writeClipboard: (text) => {
      calls.push("clipboard:" + text);
      return copy(text);
    },
    writeStderr: (line) => void calls.push("stderr:" + line),
    exit: (code) => void calls.push("exit:" + code),
  };
  return { d, calls, shown };
}

describe("fatal startup dialog (#5639, #5631)", () => {
  it("shows the cause with the detail second and quits nonzero", () => {
    const { d, calls, shown } = deps(0);
    showFatalStartupError(d, error);
    assert.deepEqual(shown, [{ type: "error", title: "GOAT 2", message: error.message, detail: error.detail, buttons: ["Quit", "Copy Details"], defaultId: 0, cancelId: 0, noLink: true }]);
    assert.deepEqual(calls, ["exit:78"]);
  });

  it("copies the message and detail before quitting", async () => {
    const { d, calls } = deps(1);
    showFatalStartupError(d, error);
    await flush();
    assert.deepEqual(calls, ["clipboard:" + error.message + "\n\n" + error.detail, "exit:78"]);
  });

  it("waits for Electron's async clipboard write before quitting", async () => {
    let written!: () => void;
    const { d, calls } = deps(1, () => new Promise<void>((resolve) => (written = resolve)));
    showFatalStartupError(d, error);
    await flush();
    assert.deepEqual(calls, ["clipboard:" + error.message + "\n\n" + error.detail], "no exit while the copy is still being written");
    written();
    await flush();
    assert.equal(calls.at(-1), "exit:78");
  });

  it("still quits when the copy fails or never finishes", async (t) => {
    const failed = deps(1, () => Promise.reject(new Error("clipboard busy")));
    showFatalStartupError(failed.d, error);
    await flush();
    assert.match(failed.calls[1]!, /Copy Details failed: Error: clipboard busy/);
    assert.equal(failed.calls[2], "exit:78");

    t.mock.timers.enable({ apis: ["setTimeout"] });
    const stuck = deps(1, () => new Promise<void>(() => undefined));
    showFatalStartupError(stuck.d, error);
    t.mock.timers.tick(FATAL_COPY_WAIT_MS - 1);
    assert.equal(stuck.calls.length, 1);
    t.mock.timers.tick(1);
    assert.deepEqual(stuck.calls.slice(1), ["exit:78"]);
  });

  it("still quits, with the detail on stderr, when the dialog cannot be shown", () => {
    const { d, calls } = deps(new Error("no display"));
    showFatalStartupError(d, error);
    assert.equal(calls.length, 2);
    assert.match(calls[0]!, /^stderr:GOAT can't write to its data folder: \/data  Fix it\.  EACCES \(the dialog failed: Error: no display\)$/);
    assert.equal(calls[1], "exit:78");
  });

  it("strips raw V8 stack frames and legacy T3 brand leftovers from visible dialog detail while keeping Copy Details diagnostic", async () => {
    const stackDetail = [
      "Part of T3 Code failed to load. Reinstalling t3code usually fixes this.",
      "",
      "Error: Cannot find module './mainSubsystems.js'\u0007",
      "    at Module._resolveFilename (node:internal/modules/cjs/loader:1234:15)",
      "    at Module._load (node:internal/modules/cjs/loader:1051:27)",
    ].join("\n");
    const { d, calls, shown } = deps(1);
    showFatalStartupError(d, {
      title: "T3 Code",
      message: "T3 Code couldn't start",
      detail: stackDetail,
      quitLabel: "Quit",
      copyLabel: "Copy Details",
      exitCode: 1,
    });
    await flush();

    const box = shown[0] as { title: string; message: string; detail: string };
    assert.equal(box.title, "GOAT");
    assert.equal(box.message, "GOAT couldn't start");
    assert.equal(box.detail.includes("at Module._resolveFilename"), false, "visible dialog must omit raw stack frames");
    assert.equal(box.detail.includes("T3 Code"), false, "visible dialog must omit T3 brand leftovers");
    assert.equal(box.detail.includes("t3code"), false, "visible dialog must omit t3code brand leftovers");
    assert.equal(box.detail.includes("\u0007"), false, "visible dialog must strip control characters");
    assert.match(box.detail, /Cannot find module/);

    const copied = calls.find((entry) => entry.startsWith("clipboard:")) ?? "";
    assert.equal(copied.includes("at Module._resolveFilename"), true, "Copy Details keeps stack frames for bug reports");
    assert.equal(copied.includes("T3 Code"), false, "Copy Details normalizes T3 brand leftovers");
    assert.equal(copied.includes("\u0007"), false, "Copy Details strips control characters");
  });

  it("caps oversized visible dialog detail to prevent native Win32/GTK dialog overflow", () => {
    const hugeDetail = "A".repeat(1200);
    const { d, shown } = deps(0);
    showFatalStartupError(d, { ...error, detail: hugeDetail });
    const box = shown[0] as { detail: string };
    assert.ok(box.detail.length <= 800, `visible detail length ${box.detail.length} exceeded 800`);
    assert.equal(box.detail.endsWith("…"), true);
  });
});
