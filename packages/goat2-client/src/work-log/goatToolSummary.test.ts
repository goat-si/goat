import { describe, expect, it } from "vitest";

import { goatToolResultIndicatesFailure, summarizeGoatToolCalls, type GoatToolSummaryCall } from "./goatToolSummary.ts";

function completed(input: unknown, output?: unknown): GoatToolSummaryCall {
  return { input, output, outcome: "completed" };
}

describe("summarizeGoatToolCalls", () => {
  it("reads a validated framed MCP result for presentation", () => {
    const body = '{"status":"error","error":{"message":"failed"}}';
    const frame = `<untrusted_tool_output_012345abcdef tool="code.run">\n${body}\n</untrusted_tool_output_012345abcdef>`;
    expect(goatToolResultIndicatesFailure([{ type: "text", text: frame }])).toBe(true);
    expect(goatToolResultIndicatesFailure([{ type: "text", text: frame.replace("</untrusted_tool_output_012345abcdef>", "</untrusted_tool_output_012345abcdee>") }])).toBe(false);
  });
  it("reads provider result envelopes without treating JSON in the message as result data", () => {
    const result = { messageId: "message-1", threadId: "actual-thread" };
    const json = JSON.stringify(result);
    const outputs = [
      result,
      { structuredContent: result },
      [{ type: "text", text: json }],
      { content: [{ text: { text: json } }], isError: false },
      json,
    ];
    const calls = outputs.map((output) =>
      completed(
        {
          toolName: "goat_thread_send",
          args: { threadId: "input-thread", message: '{"threadId":"fake"}' },
        },
        output,
      ),
    );
    expect(summarizeGoatToolCalls("thread-send", calls).label).toBe("Sent 1 message to 1 thread");
    expect(
      summarizeGoatToolCalls("thread-send", [
        completed({ toolName: "goat_thread_send", args: { threadId: "input-thread" } }),
        completed({ threadId: "input-thread" }),
      ]).label,
    ).toBe("Sent 2 messages to 1 thread");
  });

  it("excludes failed and unfinished sends even if the provider reports completed", () => {
    const calls: GoatToolSummaryCall[] = [
      completed({ threadId: "success" }, { messageId: "ok", threadId: "success" }),
      completed(
        { threadId: "failed" },
        { isError: true, structuredContent: { threadId: "failed" } },
      ),
      completed({ threadId: "failed" }, [
        { type: "text", text: JSON.stringify({ _tag: "OrchestratorMcpFailure" }) },
      ]),
      { input: { threadId: "cancelled" }, output: undefined, outcome: "unfinished" },
    ];
    expect(summarizeGoatToolCalls("thread-send", calls)).toEqual({
      label: "Sent 1 message to 1 thread",
      failedCount: 2,
    });
    expect(summarizeGoatToolCalls("thread-send", [calls[1]!])).toEqual({
      label: "Tried to send 1 message to 1 thread",
      failedCount: 1,
    });
  });

  it("does not confuse a child's failure or wait timeout with failure of the orchestration call", () => {
    const failedChild = { taskId: "task-1", status: "failed", summary: "command not found" };
    expect(
      summarizeGoatToolCalls("delegate", [completed({}, failedChild), completed({}, failedChild)]),
    ).toEqual({
      label: "Delegated 1 task",
      failedCount: 0,
    });
    expect(
      summarizeGoatToolCalls("thread-wait", [
        completed({ threadId: "thread-1" }, { threadId: "thread-1", timedOut: true }),
      ]),
    ).toEqual({
      label: "Waited on 1 thread",
      failedCount: 0,
    });
  });
});
