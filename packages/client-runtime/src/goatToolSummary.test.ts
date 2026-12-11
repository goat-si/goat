import { describe, expect, it } from "vite-plus/test";
import { resolveGoatMcpToolDefinition } from "@goat2/shared/goatMcpToolPresentation";

import { summarizeGoatToolCalls, type GoatToolSummaryCall } from "./goatToolSummary.ts";

function completed(input: unknown, output?: unknown): GoatToolSummaryCall {
  return { input, output, outcome: "completed" };
}

describe("summarizeGoatToolCalls", () => {
  it("never says GOAT Bot's notes changed when the request was refused", () => {
    const refused = completed(
      { kind: "remember", quote: "remember that staging is staging-02" },
      { outcome: "refused", reason: "busy", told: true, message: "Not changed." },
    );
    const notes = resolveGoatMcpToolDefinition("goat_channel_notes_change");
    expect(notes?.labels[2]).toBe("Requested");
    expect(summarizeGoatToolCalls(notes!.summaryAction, [refused]).label).toBe(
      "Requested GOAT Bot notes changes 1 time",
    );
  });
});
