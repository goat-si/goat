// terminalLabels.ts: label cases, a parity sweep comparing the local copy with the GOAT 1 module, and a type check
// against Pick<TerminalSummary, "label">.
import type { TerminalSummary } from "@goat2/contracts";
import * as v1 from "@goat2/shared/terminalLabels";
import { describe, expect, expectTypeOf, it } from "vitest";
import { getTerminalLabel, resolveTerminalSessionLabel, type TerminalLabelSource } from "./terminalLabels";

const UUID = "783c91cc-a413-47c7-8312-c2a5a1f05e40";

const TERMINAL_IDS = [
  "",
  "default",
  "term",
  "term-",
  "term-1",
  "term-01",
  "term-12",
  "terminal-3",
  "TERM-4",
  "Terminal-5",
  "xterm-1",
  "term-1x",
  "term-1 ",
  " term-1",
  "term--1",
  "term-1.5",
  `term-2-${UUID}`,
  `term-2-${UUID.toUpperCase()}`,
  `terminal-7-${UUID}`,
  "term-2-783c91cc",
  `term-2-${UUID}-extra`,
  `term-2-${UUID.replaceAll("-", "")}`,
  `term-2-${UUID.replace("a", "g")}`,
  `term-2_${UUID}`,
  "term-99999999999999999999",
  "term-١",
  "shell",
];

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

  it("matches GOAT 1 for every sample id", () => {
    for (const terminalId of TERMINAL_IDS) {
      expect(getTerminalLabel(terminalId), terminalId).toBe(v1.getTerminalLabel(terminalId));
    }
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

  it("matches GOAT 1 for every sample id and summary", () => {
    const summaries: Array<TerminalLabelSource | null | undefined> = [
      null,
      undefined,
      { label: "" },
      { label: " " },
      { label: "\t\n" },
      { label: "dev server" },
      { label: "  padded  " },
      { label: "\u00a0nbsp\u00a0" },
      { label: "term-9" },
    ];
    for (const terminalId of TERMINAL_IDS) {
      for (const summary of summaries) {
        expect(resolveTerminalSessionLabel(terminalId, summary), `${terminalId} ${JSON.stringify(summary)}`).toBe(
          v1.resolveTerminalSessionLabel(terminalId, summary),
        );
      }
    }
  });

  it("takes the same summary shape as GOAT 1", () => {
    expectTypeOf<TerminalLabelSource>().toEqualTypeOf<Pick<TerminalSummary, "label">>();
  });
});
