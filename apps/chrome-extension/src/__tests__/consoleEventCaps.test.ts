import { describe, expect, it } from "vitest";
import { MAX_EVENT_BUDGET, MAX_EVENT_STRING_UNITS } from "../consoleEventCaps.ts";
import { DebuggerManager, type DebuggerChromeApi } from "../debugger.ts";
import { HumanYieldManager } from "../humanYield.ts";
import type { CdpEventFrame } from "../protocol.ts";
import { UrlGuard } from "../urlGuard.ts";
import { FakeClock } from "./testHelpers.ts";

/** What the extension sends to the host for one event of the debugger. */
function emitted(method: string, params: Record<string, unknown>): Record<string, unknown> {
  const clock = new FakeClock();
  const frames: CdpEventFrame[] = [];
  const api: DebuggerChromeApi = {
    attach: async () => {},
    detach: async () => {},
    sendCommand: async () => ({}),
    getTargets: async () => [],
    getTab: async () => null,
    getWindow: async () => null,
    isAllowedFileSchemeAccess: async () => false,
    getExtensionId: () => "abcdefghijklmnopabcdefghijklmnop",
  };
  const humanYield = new HumanYieldManager(
    { emitYield: () => {}, emitResume: () => {}, detachTabOnYield: async () => {} },
    clock,
  );
  const callbacks = {
    emitCdpEvent: (frame: CdpEventFrame) => frames.push(frame),
    emitCdpDetach: () => {},
    emitHumanYield: () => {},
    emitTabRemoved: () => {},
  };
  const manager = new DebuggerManager(api, new UrlGuard(), humanYield, callbacks, clock);
  manager.handleDebuggerEvent({ tabId: 10 }, method, params);
  expect(frames).toHaveLength(1);
  return frames[0]?.params ?? {};
}

function strings(value: unknown): string[] {
  if (typeof value === "string") return [value];
  return value !== null && typeof value === "object" ? Object.values(value).flatMap(strings) : [];
}

const HUGE = "x".repeat(300_000);

describe("console and exception events sent to the host", () => {
  it("caps every string of a console event, nested previews included", () => {
    const params = {
      type: "error",
      executionContextId: 3,
      timestamp: 1234.5,
      args: [
        { type: "string", value: HUGE },
        {
          type: "object",
          subtype: "error",
          className: "Error",
          description: HUGE,
          preview: { type: "object", subtype: "error", description: HUGE, properties: [{ name: "message", type: "string", value: HUGE }] },
        },
        {
          type: "object",
          subtype: "map",
          description: "Map(1)",
          preview: { entries: [{ key: { description: HUGE }, value: { subtype: "regexp", description: HUGE } }] },
        },
        { type: "object", subtype: "regexp", description: HUGE },
      ],
      stackTrace: { callFrames: [{ functionName: HUGE, url: HUGE, lineNumber: 1 }] },
    };
    const sent = emitted("Runtime.consoleAPICalled", params);
    const lengths = strings(sent).map((s) => s.length);
    expect(Math.max(...lengths)).toBe(MAX_EVENT_STRING_UNITS);
    expect(lengths.filter((n) => n === MAX_EVENT_STRING_UNITS)).toHaveLength(9);
    expect(sent).toMatchObject({ type: "error", executionContextId: 3, timestamp: 1234.5 });
    expect((sent["args"] as Record<string, unknown>[])[2]).toMatchObject({ subtype: "map", description: "Map(1)" });
    // Chrome's own object stays as it was.
    expect(params.args[0]?.value).toBe(HUGE);
  });

  it("caps exception events", () => {
    const sent = emitted("Runtime.exceptionThrown", {
      timestamp: 1,
      exceptionDetails: { text: HUGE, url: HUGE, exception: { className: "Error", description: HUGE } },
    });
    expect(strings(sent).map((s) => s.length).sort()).toEqual([5, ...Array<number>(3).fill(MAX_EVENT_STRING_UNITS)].sort());
  });

  it("never cuts a surrogate pair in half", () => {
    for (const lead of ["", "a"]) {
      const sent = emitted("Runtime.consoleAPICalled", {
        type: "log",
        args: [{ type: "string", value: lead + "\u{1F600}".repeat(MAX_EVENT_STRING_UNITS) }],
      });
      const [text = ""] = strings(sent["args"]).filter((s) => s.length > 10);
      expect(text).not.toMatch(/\p{Surrogate}/u);
      expect(text.length).toBe(MAX_EVENT_STRING_UNITS - lead.length);
    }
  });

  it.each([
    ["long", 200, 300_000],
    ["middling", 60_000, 1_000],
    ["tiny", 500_000, 1],
  ])("bounds an event with many %s arguments and keeps its own fields", (_size, count, length) => {
    const args = Array.from({ length: count }, () => ({ type: "string", value: "x".repeat(length) }));
    const sent = emitted("Runtime.consoleAPICalled", { args, type: "warning", executionContextId: 1 });
    expect(sent).toMatchObject({ type: "warning", executionContextId: 1 });
    expect(JSON.stringify(sent).length).toBeLessThan(MAX_EVENT_BUDGET * 1.1);
    // A string is there up to the cap or not at all: a shorter cut could show a part of a secret.
    const shown = (sent["args"] as { value: string }[]).map((arg) => arg.value).filter((text) => text.startsWith("x"));
    expect(new Set(shown.map((text) => text.length))).toEqual(new Set([Math.min(length, MAX_EVENT_STRING_UNITS)]));
  });

  it("leaves other events and short lines untouched", () => {
    const navigated = { frame: { id: "f", url: HUGE } };
    expect(emitted("Page.frameNavigated", navigated)).toEqual(navigated);
    const line = { type: "log", args: [{ type: "string", value: "hello \u{1F600}" }, { type: "undefined" }, null, 4, true] };
    expect(emitted("Runtime.consoleAPICalled", line)).toEqual(line);
  });
});
