import { describe, expect, it } from "vite-plus/test";

import {
  collectTurnThreadTargets,
  keptResultPlace,
  readGoatThreadCall,
  type TurnThreadEntry,
  type TurnThreadItem,
} from "./turnThreadTargets.ts";

const created = (targetThreadId: string, title: string | null = null): TurnThreadItem => ({
  type: "thread_created",
  status: "completed",
  targetThreadId,
  title,
});
const call = (toolName: string, input: unknown, output: unknown, outputOmitted?: boolean): TurnThreadItem => ({
  type: "dynamic_tool",
  status: "completed",
  toolName,
  input,
  output,
  ...(outputOmitted === undefined ? {} : { outputOmitted }),
});
const entries = (...items: TurnThreadItem[]): TurnThreadEntry<string>[] =>
  items.map((item, index) => ({ runId: "r1", item, ref: `row-${index}` }));

describe("turn thread targets", () => {
  it("keeps the stored call of an Antigravity remote launch so its kept output can place the thread", () => {
    // The log as the host keeps it: thread_created names no machine, the call keeps only its compact metadata.
    const targets = collectTurnThreadTargets(
      entries(
        created("t-remote", "P0 Fix"),
        call("goat.goat_call", { path: "thread.launch" }, { threadId: "t-remote" }, true),
        call("mcp_goat_goat_call", { path: "task.create" }, { threadId: "t-task", taskId: "task-1" }, true),
      ),
    ).get("r1");
    expect(targets).toEqual([
      { threadId: "t-remote", title: "P0 Fix", via: "launch", host: null, nodeId: null, result: "row-1" },
      { threadId: "t-task", title: null, via: "launch", host: null, nodeId: null, result: "row-2" },
    ]);
    const kept = call(
      "goat.goat_call",
      { path: "thread.launch" },
      { threadId: "t-remote", runId: "rr-1", host: "cc-03", peerNodeId: "peer-c3" },
    );
    expect(keptResultPlace("t-remote", kept)).toEqual({ threadId: "t-remote", host: "cc-03", nodeId: "peer-c3" });
    expect(keptResultPlace("t-other", kept)).toBeNull();
    // The stored metadata itself never places a thread.
    expect(keptResultPlace("t-remote", call("goat.goat_call", { path: "thread.launch" }, { threadId: "t-remote" }, true))).toBeNull();
  });

  it("places a thread_created item by the whole launch result, and keeps a send to another machine apart", () => {
    const targets = collectTurnThreadTargets(
      entries(
        created("t-remote"),
        call("goat_thread_launch", { title: "Studio probe", host: "Mac Studio" }, { threadId: "t-remote", host: "Mac Studio", peerNodeId: "peer-b" }),
        call("goat_thread_send", { threadId: "t-same" }, { threadId: "t-same", messageId: "m-1" }),
        call("goat_thread_send", { threadId: "t-same", host: "Mac Studio" }, { threadId: "t-same", messageId: "m-2", host: "Mac Studio" }),
        // A send to the launched thread folds into its launch card.
        call("goat_thread_send", { threadId: "t-remote" }, { threadId: "t-remote", messageId: "m-3", host: "Mac Studio", peerNodeId: "peer-b" }),
      ),
    ).get("r1");
    expect(targets).toEqual([
      { threadId: "t-remote", title: "Studio probe", via: "launch", host: "Mac Studio", nodeId: "peer-b" },
      { threadId: "t-same", title: null, via: "send", host: null, nodeId: null },
      { threadId: "t-same", title: null, via: "send", host: "Mac Studio", nodeId: null },
    ]);
  });

  it("reads launches, batches and task.create under every provider spelling, and nothing else", () => {
    expect(readGoatThreadCall(call("Run mcp_goat_goat_call", { path: "thread.launch" }, { threadId: "t1" }))).toMatchObject({ kind: "launch", threadIds: ["t1"], placed: true });
    expect(readGoatThreadCall(call("mcp__goat__goat_task_create", {}, { threadId: "t2", taskId: "k" }))).toMatchObject({ kind: "task", threadIds: ["t2"] });
    expect(readGoatThreadCall(call("goat.create_threads", {}, { threads: [{ threadId: "a" }, { threadId: "b" }] }))).toMatchObject({ kind: "create_many", threadIds: ["a", "b"] });
    expect(readGoatThreadCall(call("goat.goat_call", { path: "thread.read" }, { threadId: "t1" }))).toBeNull();
    expect(readGoatThreadCall({ ...call("goat_thread_launch", {}, { threadId: "t1" }), status: "running" })).toBeNull();
  });
});
