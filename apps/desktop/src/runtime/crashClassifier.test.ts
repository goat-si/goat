import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  classifyCrashText,
  classifyProcessExit,
  crashCategoryOf,
  createDesktopCrashRecorder,
} from "./crashClassifier.ts";

describe("desktop crashClassifier", () => {
  it("classifies Electron process exit reasons and Unix signals with parity to Rust crash_class", () => {
    assert.equal(classifyProcessExit({ reason: "oom", exitCode: 137 }), "process_oom");
    assert.equal(classifyProcessExit({ reason: "unresponsive", exitCode: 0 }), "watchdog");
    assert.equal(classifyProcessExit({ reason: "crashed", exitCode: 11 }), "signal");
    assert.equal(classifyProcessExit({ reason: "ipc-disconnected", exitCode: 1 }), "ipc_disconnect");
    assert.equal(classifyProcessExit({ reason: "clean-exit", exitCode: 0 }), null);
    assert.equal(classifyProcessExit({ reason: "killed", exitCode: 137 }), null);
    assert.equal(classifyProcessExit({ signal: 11 }), "signal");
    assert.equal(classifyProcessExit({ signal: 9 }), null);
    assert.equal(classifyProcessExit({ signal: 15 }), null);
    assert.equal(classifyProcessExit({ exitCode: 101 }), "panic");
  });

  it("classifies anchored diagnostic text without false positives on routine logs", () => {
    assert.equal(
      classifyCrashText("FATAL ERROR: Ineffective mark-compacts near heap limit Allocation failed - JavaScript heap out of memory"),
      "process_oom",
    );
    assert.equal(classifyCrashText("event-loop stall watchdog triggered"), "watchdog");
    assert.equal(classifyCrashText("low-memory watchdog [warning] (rss_high): rss=900 MiB"), null);
    assert.equal(classifyCrashText("low-memory watchdog: off (GOAT2_LOW_MEMORY_WATCHDOG=0)"), null);
    assert.equal(
      classifyCrashText("thread 'worker' panicked at src/main.rs:10:5 (terminated by signal SIGABRT)"),
      "panic",
    );
    assert.equal(classifyCrashText("child terminated by signal SIGSEGV"), "signal");
    assert.equal(classifyCrashText("terminated by signal SIGKILL"), null);
    assert.equal(classifyCrashText("Error [ERR_IPC_CHANNEL_CLOSED]: Channel closed"), "ipc_disconnect");
    assert.equal(classifyCrashText("main window render process gone: oom exit=137 crashClass=process_oom"), "process_oom");
    assert.equal(classifyCrashText("main window render process gone: crashed exit=11 crashClass=signal"), "signal");
    assert.equal(classifyCrashText("main window render process gone: clean-exit exit=0"), null);
    assert.equal(classifyCrashText("main window render process gone: killed exit=137, reload in 500 ms"), null);
    assert.equal(classifyCrashText("signal 9"), null);
    assert.equal(classifyCrashText("exit 137"), null);
  });

  it("maps categories and aggregates counts without storing raw exit text", () => {
    assert.equal(crashCategoryOf("process_oom"), "oom");
    assert.equal(crashCategoryOf("watchdog"), "watchdog");
    assert.equal(crashCategoryOf("panic"), "panic");
    assert.equal(crashCategoryOf("signal"), "signal");
    assert.equal(crashCategoryOf("ipc_disconnect"), "ipc_disconnect");
    assert.equal(crashCategoryOf("v8_abort"), "runtime_fatal");

    const recorder = createDesktopCrashRecorder();
    recorder.record(null);
    recorder.record("process_oom");
    recorder.record("signal");
    recorder.record("process_oom");
    assert.deepEqual(recorder.summary(), {
      total: 3,
      latest: "process_oom",
      counts: { process_oom: 2, signal: 1 },
    });
  });
});
