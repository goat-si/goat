import { describe, expect, it } from "vite-plus/test";

import {
  isActiveSubagentStatus,
  isTerminalSubagentStatus,
  waitingOnSubagentsLabel,
} from "./subagentRuntime.ts";

describe("subagentRuntime status helpers", () => {
  it("classifies terminal and active subagent statuses", () => {
    expect(isTerminalSubagentStatus("completed")).toBe(true);
    expect(isTerminalSubagentStatus("failed")).toBe(true);
    expect(isTerminalSubagentStatus("cancelled")).toBe(true);
    expect(isTerminalSubagentStatus("interrupted")).toBe(true);
    expect(isTerminalSubagentStatus("running")).toBe(false);
    expect(isActiveSubagentStatus("running")).toBe(true);
    expect(isActiveSubagentStatus("completed")).toBe(false);
  });

  it("formats waitingOnSubagentsLabel for singular and plural counts", () => {
    expect(waitingOnSubagentsLabel(1)).toBe("Waiting on a subagent");
    expect(waitingOnSubagentsLabel(3)).toBe("Waiting on 3 subagents");
  });
});
