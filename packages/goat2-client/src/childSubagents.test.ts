import { describe, expect, it } from "vitest";
import {
  childSubagentTitle,
  delegatedTaskSummary,
  firstLine,
  mapChildNotificationOutcome,
  mapChildSubagentStatus,
  parseChildCompletionWakeHeader,
  validProviderSlug,
} from "./childSubagents.ts";

describe("child subagent helpers", () => {
  it("parses the host's child wake header and nothing else", () => {
    expect(parseChildCompletionWakeHeader('[child thread thr_a "Fix it" finished: completed]\nbody')).toEqual({
      childThreadId: "thr_a", title: "Fix it", status: "completed",
    });
    expect(parseChildCompletionWakeHeader('[child thread thr_a "" finished: failed]')).toEqual({ childThreadId: "thr_a", title: "", status: "failed" });
    expect(parseChildCompletionWakeHeader('[child thread thr_a "t" finished: completed]', "thr_b")).toBeNull();
    expect(parseChildCompletionWakeHeader("<remote_reports>[child thread thr_a ...")).toBeNull();
    expect(parseChildCompletionWakeHeader('[child thread thr_a "t" finished: completed] trailing')).toBeNull();
  });

  it("takes the first non-empty line, collapsed and cut with an ellipsis", () => {
    expect(firstLine("\n  hello   world \nsecond")).toBe("hello world");
    expect(firstLine("abcdef", 4)).toBe("abc…");
    expect(firstLine("abcdef", 1)).toBe("…");
    expect(firstLine("abc", 0)).toBe("");
    expect(firstLine(" \r\n ")).toBe("");
  });

  it("accepts only v1 provider slugs, else the fallback, else unknown", () => {
    expect(validProviderSlug(" codex ")).toBe("codex");
    expect(validProviderSlug("9codex", "claude")).toBe("claude");
    expect(validProviderSlug("a".repeat(65), "x y")).toBe("unknown");
    expect(validProviderSlug(null, null)).toBe("unknown");
    expect(validProviderSlug("a".repeat(64))).toBe("a".repeat(64));
  });

  it("maps child statuses to v1 subagent status and notification outcome", () => {
    expect(["completed", "failed", "stopped"].map(mapChildSubagentStatus)).toEqual(["completed", "failed", "interrupted"]);
    expect([undefined, "completed", "failed", "stopped"].map(mapChildNotificationOutcome)).toEqual(["completed", "completed", "failed", "cancelled"]);
  });

  it("titles a child row by its card, then its task, then Subagent", () => {
    expect(childSubagentTitle(" Card ", "task")).toBe("Card");
    expect(childSubagentTitle("  ", "\n do the thing \n more")).toBe("do the thing");
    expect(childSubagentTitle(undefined, "")).toBe("Subagent");
  });

  it("words the delegated-task notification by outcome", () => {
    expect(delegatedTaskSummary("T", "completed")).toBe('Delegated task "T" finished');
    expect(delegatedTaskSummary("T", "failed")).toBe('Delegated task "T" failed');
    expect(delegatedTaskSummary("T", "cancelled")).toBe('Delegated task "T" stopped');
  });
});
