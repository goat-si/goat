import { describe, expect, it } from "vitest";
import { TERMINAL_IDLE_FOLD_MS } from "@goat2/client";
import { classifyTerminalRow, terminalRowState, type TerminalRowFacts } from "./terminalRows.ts";

const live: TerminalRowFacts = { live: true, status: "running", exitCode: null, signal: null, commandRunning: false, lastActivityAt: 0 };
const at = (now: number, extra: Partial<{ machineOffline: boolean; openInActiveSpace: boolean }> = {}) => ({ machineOffline: false, openInActiveSpace: false, now, ...extra });

describe("terminal rows", () => {
  it("keeps a live terminal active until 10 quiet minutes, longer while a command runs or a Space shows it", () => {
    expect(classifyTerminalRow(live, at(TERMINAL_IDLE_FOLD_MS - 1))).toBe("active");
    expect(classifyTerminalRow(live, at(TERMINAL_IDLE_FOLD_MS))).toBe("idle");
    expect(classifyTerminalRow({ ...live, commandRunning: true }, at(TERMINAL_IDLE_FOLD_MS * 3))).toBe("active");
    expect(classifyTerminalRow(live, at(TERMINAL_IDLE_FOLD_MS * 3, { openInActiveSpace: true }))).toBe("active");
  });

  it("files a clean exit as idle and keeps a failed one in view", () => {
    expect(classifyTerminalRow({ ...live, live: false }, at(1))).toBe("idle");
    expect(classifyTerminalRow({ ...live, status: "exited", exitCode: 1 }, at(TERMINAL_IDLE_FOLD_MS * 9))).toBe("active");
    expect(terminalRowState({ ...live, status: "exited", signal: 15 }, false)).toBe("exited_error");
  });

  it("files every terminal of an offline machine apart", () => {
    expect(classifyTerminalRow(live, at(1, { machineOffline: true }))).toBe("offline");
    expect(terminalRowState(live, true)).toBe("host_offline");
  });
});
