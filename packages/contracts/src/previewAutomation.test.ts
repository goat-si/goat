import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import {
  PreviewAutomationClickInput,
  PreviewAutomationReloadInput,
  PreviewAutomationScrollInput,
  PreviewAutomationWaitForInput,
} from "./previewAutomation.ts";

describe("preview automation input bounds and contradiction guards", () => {
  it("rejects unbounded reload/wait timeouts and contradictory wait targets", () => {
    const decodeReload = Schema.decodeUnknownSync(PreviewAutomationReloadInput);
    for (const input of [{ readiness: "none" }, { timeoutMs: 0 }, { timeoutMs: 60_001 }])
      expect(() => decodeReload(input)).toThrow();

    const decodeWait = Schema.decodeUnknownSync(PreviewAutomationWaitForInput);
    const legacy = { selector: "#done", text: "Done", urlIncludes: "#done" };
    expect(decodeWait(legacy)).toEqual(legacy);
    for (const input of [
      {},
      { state: "hidden", text: "Done" },
      { selector: "#one", locator: "#two" },
      { loadState: "commit" },
      { loadState: "networkIdle", timeoutMs: 60_001 },
      { urlGlob: "x".repeat(2049) },
    ])
      expect(() => decodeWait(input)).toThrow();
  });

  it("refuses invalid click checked combinations and scroll inputs without delta or ambiguous targets", () => {
    const decodeClick = Schema.decodeUnknownSync(PreviewAutomationClickInput);
    for (const input of [
      { x: 4, y: 8, checked: true },
      { locator: "#terms", checked: false, button: "right" },
      { locator: "#terms", checked: true, clickCount: 2 },
      { locator: "#terms", modifiers: ["Super"] },
    ])
      expect(() => decodeClick(input)).toThrow();

    const decodeScroll = Schema.decodeUnknownSync(PreviewAutomationScrollInput);
    for (const input of [
      {},
      { x: 10, y: 10 },
      { x: 10, deltaY: 5 },
      { locator: "#a", selector: "#b" },
      { locator: "#a", x: 1, y: 2, deltaY: 5 },
    ])
      expect(() => decodeScroll(input)).toThrow();
  });
});
