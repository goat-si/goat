import { describe, expect, it } from "vitest";
import {
  parseChildCompletionWakeHeader,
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
});
