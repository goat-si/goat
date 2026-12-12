import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { showFatalStartupError, type FatalStartupDialogDeps } from "./fatalStartupDialog.ts";

const error = { title: "GOAT 2", message: "GOAT can't write to its data folder", detail: "/data\n\nFix it.\n\nEACCES", quitLabel: "Quit", copyLabel: "Copy Details", exitCode: 78 };

function deps(answer: number | Error) {
  const calls: string[] = [];
  const shown: unknown[] = [];
  const d: FatalStartupDialogDeps = {
    showMessageBoxSync: (options) => {
      shown.push(options);
      if (answer instanceof Error) throw answer;
      return answer;
    },
    writeClipboard: (text) => void calls.push("clipboard:" + text),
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

  it("copies the message and detail before quitting", () => {
    const { d, calls } = deps(1);
    showFatalStartupError(d, error);
    assert.deepEqual(calls, ["clipboard:" + error.message + "\n\n" + error.detail, "exit:78"]);
  });

  it("still quits, with the detail on stderr, when the dialog cannot be shown", () => {
    const { d, calls } = deps(new Error("no display"));
    showFatalStartupError(d, error);
    assert.equal(calls.length, 2);
    assert.match(calls[0]!, /^stderr:GOAT can't write to its data folder: \/data  Fix it\.  EACCES \(the dialog failed: Error: no display\)$/);
    assert.equal(calls[1], "exit:78");
  });
});
