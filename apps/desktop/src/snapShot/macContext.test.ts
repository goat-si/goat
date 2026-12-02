import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  ACCESSIBILITY_TIMEOUT_MS,
  ACTIVE_WINDOW_TIMEOUT_MS,
  MAC_CONTEXT_MAX_BUFFER,
  MAX_ACCESSIBILITY_SUMMARY_CHARS,
  OSASCRIPT_BINARY,
  readMacActiveWindowContext,
  sanitizeAccessibilitySummary,
  type MacContextExecOptions,
} from "./index.ts";

describe("readMacActiveWindowContext", () => {
  it("returns undefined on non-darwin platforms without invoking osascript or accessibility check", async () => {
    let execCalled = false;
    let axCalled = false;

    const result = await readMacActiveWindowContext(
      { includeAccessibility: true },
      {
        platform: "linux",
        execFile: async () => {
          execCalled = true;
          return { stdout: "", stderr: "" };
        },
        checkAccessibilityAccess: () => {
          axCalled = true;
          return true;
        },
      },
    );

    assert.equal(result, undefined);
    assert.equal(execCalled, false);
    assert.equal(axCalled, false);
  });

  it("queries frontmost app and window via /usr/bin/osascript, skipping tiny macOS sharing indicators", async () => {
    const calls: Array<{
      readonly file: string;
      readonly args: readonly string[];
      readonly options: MacContextExecOptions;
    }> = [];
    const fixedDate = new Date("2026-12-02T14:30:00.000Z");

    const lookupPayload = JSON.stringify({
      owner: {
        name: "Visual Studio Code\u0000",
        processId: 1234,
        bundleId: "com.microsoft.VSCode\u0007",
      },
      windows: [
        {
          id: 10,
          title: "Window",
          bounds: { x: 100, y: 40, width: 66, height: 20 },
          alpha: 1,
        },
        {
          id: 11,
          title: "",
          bounds: { x: 0, y: 0, width: 1200, height: 800 },
          alpha: 0,
        },
        {
          id: 12,
          title: "ipc.ts — goat2\u0000\n",
          bounds: { x: 10, y: 20, width: 1200, height: 800 },
          alpha: 1,
        },
      ],
    });

    const ctx = await readMacActiveWindowContext(
      { includeAccessibility: false },
      {
        platform: "darwin",
        execFile: async (file, args, options) => {
          calls.push({ file, args, options });
          return { stdout: lookupPayload, stderr: "" };
        },
        checkAccessibilityAccess: () => {
          throw new Error("should not check accessibility when includeAccessibility is false");
        },
        now: () => fixedDate,
      },
    );

    assert.equal(calls.length, 1);
    assert.equal(calls[0]?.file, OSASCRIPT_BINARY);
    assert.equal(calls[0]?.args[0], "-l");
    assert.equal(calls[0]?.args[1], "JavaScript");
    assert.equal(calls[0]?.args[2], "-e");
    assert.deepEqual(calls[0]?.options, {
      timeout: ACTIVE_WINDOW_TIMEOUT_MS,
      maxBuffer: MAC_CONTEXT_MAX_BUFFER,
    });

    assert.deepEqual(ctx, {
      appName: "Visual Studio Code",
      windowTitle: "ipc.ts — goat2",
      bundleId: "com.microsoft.VSCode",
      capturedAt: "2026-12-02T14:30:00.000Z",
    });
  });

  it("includes bounded, deduplicated, sanitized accessibility summary only when enabled and granted", async () => {
    const calls: Array<{ readonly options: MacContextExecOptions }> = [];
    const fixedDate = new Date("2026-12-02T14:31:00.000Z");

    const lookupPayload = JSON.stringify({
      owner: { name: "Safari", processId: 200, bundleId: "com.apple.Safari" },
      windows: [
        { id: 1, title: "Docs", bounds: { x: 0, y: 0, width: 900, height: 700 }, alpha: 1 },
      ],
    });

    const longLine = "A".repeat(MAX_ACCESSIBILITY_SUMMARY_CHARS + 250);
    const axStdout = `Docs\u0000\nSave\u0007Changes\nDocs\n\nSave Changes\n${longLine}`;

    const ctx = await readMacActiveWindowContext(
      { includeAccessibility: true },
      {
        platform: "darwin",
        checkAccessibilityAccess: () => true,
        execFile: async (_file, _args, options) => {
          calls.push({ options });
          if (calls.length === 1) {
            return { stdout: lookupPayload, stderr: "" };
          }
          return { stdout: axStdout, stderr: "" };
        },
        now: () => fixedDate,
      },
    );

    assert.equal(calls.length, 2);
    assert.equal(calls[0]?.options.timeout, ACTIVE_WINDOW_TIMEOUT_MS);
    assert.equal(calls[1]?.options.timeout, ACCESSIBILITY_TIMEOUT_MS);
    assert.ok(ctx !== undefined);
    assert.equal(ctx.appName, "Safari");
    assert.equal(ctx.windowTitle, "Docs");
    assert.equal(ctx.bundleId, "com.apple.Safari");
    assert.ok(ctx.accessibilitySummary !== undefined);
    assert.ok(ctx.accessibilitySummary.length <= MAX_ACCESSIBILITY_SUMMARY_CHARS);
    assert.equal(ctx.accessibilitySummary.includes("\u0000"), false);
    assert.equal(ctx.accessibilitySummary.includes("\u0007"), false);
    const summaryLines = ctx.accessibilitySummary.split("\n");
    assert.equal(summaryLines[0], "Docs");
    assert.equal(summaryLines[1], "Save Changes");
    assert.equal(summaryLines.filter((line) => line === "Docs").length, 1);
  });

  it("skips accessibility query when accessibility access is denied", async () => {
    let execCount = 0;
    const lookupPayload = JSON.stringify({
      owner: { name: "Terminal", processId: 50, bundleId: "com.apple.Terminal" },
      windows: [{ id: 2, title: "zsh", bounds: { x: 0, y: 0, width: 800, height: 500 }, alpha: 1 }],
    });

    const ctx = await readMacActiveWindowContext(
      { includeAccessibility: true },
      {
        platform: "darwin",
        checkAccessibilityAccess: () => false,
        execFile: async () => {
          execCount += 1;
          return { stdout: lookupPayload, stderr: "" };
        },
        now: () => new Date("2026-12-02T14:32:00.000Z"),
      },
    );

    assert.equal(execCount, 1);
    assert.deepEqual(ctx, {
      appName: "Terminal",
      windowTitle: "zsh",
      bundleId: "com.apple.Terminal",
      capturedAt: "2026-12-02T14:32:00.000Z",
    });
  });

  it("fails open when active window or accessibility osascript times out or returns invalid JSON", async () => {
    // 1. Both fail -> returns undefined, never throws.
    const failedBoth = await readMacActiveWindowContext(
      { includeAccessibility: true },
      {
        platform: "darwin",
        checkAccessibilityAccess: () => true,
        execFile: async () => {
          throw new Error("osascript timed out");
        },
      },
    );
    assert.equal(failedBoth, undefined);

    // 2. Malformed JSON -> returns undefined.
    const badJson = await readMacActiveWindowContext(
      { includeAccessibility: false },
      {
        platform: "darwin",
        execFile: async () => ({ stdout: "{not valid json", stderr: "" }),
      },
    );
    assert.equal(badJson, undefined);

    // 3. Active window succeeds, accessibility throws -> still returns app/window context.
    let call = 0;
    const partial = await readMacActiveWindowContext(
      { includeAccessibility: true },
      {
        platform: "darwin",
        checkAccessibilityAccess: () => true,
        execFile: async () => {
          call += 1;
          if (call === 1) {
            return {
              stdout: JSON.stringify({
                owner: { name: "Finder", processId: 10, bundleId: "com.apple.finder" },
                windows: [{ id: 3, title: "Desktop", bounds: { x: 0, y: 0, width: 600, height: 400 }, alpha: 1 }],
              }),
              stderr: "",
            };
          }
          throw new Error("AX timeout");
        },
        now: () => new Date("2026-12-02T14:33:00.000Z"),
      },
    );
    assert.deepEqual(partial, {
      appName: "Finder",
      windowTitle: "Desktop",
      bundleId: "com.apple.finder",
      capturedAt: "2026-12-02T14:33:00.000Z",
    });
  });

  it("sanitizeAccessibilitySummary deduplicates, strips control chars, and caps length", () => {
    assert.equal(sanitizeAccessibilitySummary("   \u0000\n\r\t  "), undefined);
    assert.equal(
      sanitizeAccessibilitySummary("Line 1\r\nLine 1\nLine\u00012\nLine 2"),
      "Line 1\nLine 2",
    );
    const capped = sanitizeAccessibilitySummary("x".repeat(2000), 100);
    assert.equal(capped?.length, 100);
  });

  it("returns undefined when the frontmost app matches selfProcessId without running accessibility script", async () => {
    let calls = 0;
    const result = await readMacActiveWindowContext(
      { includeAccessibility: true },
      {
        platform: "darwin",
        selfProcessId: 9999,
        checkAccessibilityAccess: () => true,
        execFile: async () => {
          calls += 1;
          return {
            stdout: JSON.stringify({
              owner: { name: "GOAT", processId: 9999, bundleId: "si.goat.goat2.dev" },
              windows: [{ id: 1, title: "Private Thread", bounds: { x: 0, y: 0, width: 1000, height: 800 }, alpha: 1 }],
            }),
            stderr: "",
          };
        },
      },
    );
    assert.equal(result, undefined);
    assert.equal(calls, 1);
  });
});
