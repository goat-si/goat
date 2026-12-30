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

  it("caps oversized visible dialog detail to prevent native Win32/GTK dialog overflow", () => {
    const hugeDetail = "A".repeat(1200);
    const { d, shown } = deps(0);
    showFatalStartupError(d, { ...error, detail: hugeDetail });
    const box = shown[0] as { detail: string };
    assert.ok(box.detail.length <= 800, `visible detail length ${box.detail.length} exceeded 800`);
    assert.equal(box.detail.endsWith("…"), true);
  });
});
