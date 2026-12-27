import { describe, expect, it } from "vitest";
import { getTerminalLabel, resolveTerminalSessionLabel } from "./terminalLabels.ts";

const UUID = "783c91cc-a413-47c7-8312-c2a5a1f05e40";

describe("getTerminalLabel", () => {
  it.each([
    ["term-1", "Terminal 1"],
    ["term-01", "Terminal 01"],
    ["terminal-3", "Terminal 3"],
    ["TERM-4", "Terminal 4"],
    [`term-2-${UUID}`, "Terminal 2"],
    [`term-2-${UUID.toUpperCase()}`, "Terminal 2"],
    ["term-2-783c91cc", "term-2-783c91cc"],
    ["xterm-1", "xterm-1"],
    ["term-", "term-"],
    ["default", "default"],
    ["", ""],
  ])("labels %j as %j", (terminalId, expected) => {
    expect(getTerminalLabel(terminalId)).toBe(expected);
  });
});

describe("resolveTerminalSessionLabel", () => {
  it("prefers a trimmed non-empty label and falls back to the id label", () => {
    expect(resolveTerminalSessionLabel("term-1", { label: "  build  " })).toBe("build");
    expect(resolveTerminalSessionLabel("term-1", { label: "   " })).toBe("Terminal 1");
    expect(resolveTerminalSessionLabel("term-1", { label: "" })).toBe("Terminal 1");
    expect(resolveTerminalSessionLabel("shell", null)).toBe("shell");
    expect(resolveTerminalSessionLabel("term-3", undefined)).toBe("Terminal 3");
  });
});
