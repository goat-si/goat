import type { MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import type { CommandDispatchOptions, HostCommandBody } from "./forgeCommands.ts";
import { threadKey } from "./threadIdentity.ts";
import type { CommandResult } from "./wire.ts";
import {
  TERMINAL_INPUT_CHUNK_UNITS,
  TERMINAL_INPUT_MAX_QUEUED_UNITS,
  createWorkspaceCommands,
  legacyWorktreeWriteBlocked,
  splitTerminalInput,
  writeTerminalInput,
  type TerminalInputFrame,
  type TerminalInputQueue,
  type WorkspaceCommandPort,
} from "./workspaceCommands.ts";

const remote: MachineRef = { nodeId: "node-b", name: "Studio" };
const ok = (value?: CommandResult["value"]): CommandResult => ({ type: "command_result", reqId: "r", ok: true, ...(value ? { value } : {}) });

type FakeCard = { id: string; machine?: MachineRef; legacy?: boolean; cwd?: string; engine: { cwd: string }; workspace?: { root?: string; worktreePath?: string } };
const card = (c: FakeCard) => c as unknown as ThreadCard;

function fakePort(cards: Record<string, ThreadCard> = {}, answer: (body: HostCommandBody) => CommandResult = () => ok()) {
  const calls: Array<{ body: HostCommandBody; id: string | undefined; options: CommandDispatchOptions | undefined }> = [];
  const recorded: Array<[string, unknown]> = [];
  const forgotten: string[] = [];
  const port: WorkspaceCommandPort = {
    sendCommand: (body, id, options) => {
      calls.push({ body, id, options });
      return Promise.resolve(answer(body));
    },
    newId: () => "new-id",
    resolveThreadTarget: (threadId, machine) => (machine ? { threadId, machine } : { threadId }),
    panelThreadFields: (threadId, machine) => ({ ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }),
    workspaceScope: (scope) => (scope?.machine ? { ...(scope.threadId ? { threadId: scope.threadId } : {}), machine: scope.machine } : {}),
    resolveTerminalScope: (_id, scope) => (scope?.machine ? { threadId: scope.threadId ?? "t", machine: scope.machine } : {}),
    recordTerminalScope: (terminalId, target) => { recorded.push([terminalId, target]); },
    forgetTerminal: (terminalId) => { forgotten.push(terminalId); },
    vcsTimeoutMs: () => 30_000,
    cards: () => cards,
    legacyWorktree: {
      isLegacy: (c) => (c as unknown as FakeCard).legacy === true,
      effectiveCwd: (c) => (c as unknown as FakeCard).cwd ?? null,
      reason: "update the machine",
    },
  };
  return { port, calls, recorded, forgotten };
}

describe("workspace file commands", () => {
  it("refuses a write to a legacy worktree card before it reaches the host", async () => {
    const { port, calls } = fakePort({ t1: card({ id: "t1", legacy: true, engine: { cwd: "/w" } }) });
    const result = await createWorkspaceCommands(port).workspaceWriteFile({ threadId: "t1", cwd: "/w", relativePath: "a", contents: "x" } as never);
    expect(calls).toEqual([]);
    expect(result).toEqual({
      type: "command_result",
      reqId: "new-id",
      ok: false,
      error: { code: "failed_precondition", reason: "worktree_host_update_required", message: "update the machine", retryable: false },
    });
  });

  it("matches a card-less local write by folder: blocked only when a legacy card owns it and no current card does", () => {
    const legacy = card({ id: "a", legacy: true, engine: { cwd: "/main" }, workspace: { worktreePath: " /wt " } });
    const current = card({ id: "b", cwd: "/wt", engine: { cwd: "/main" } });
    const legacyWorktree = { isLegacy: (c: ThreadCard) => (c as unknown as FakeCard).legacy === true, effectiveCwd: (c: ThreadCard) => (c as unknown as FakeCard).cwd ?? null };
    expect(legacyWorktreeWriteBlocked({ a: legacy }, { threadId: "gone", cwd: "/wt" }, legacyWorktree)).toBe(true);
    expect(legacyWorktreeWriteBlocked({ a: legacy, b: current }, { threadId: "gone", cwd: "/wt" }, legacyWorktree)).toBe(false);
    expect(legacyWorktreeWriteBlocked({ a: legacy }, { threadId: "gone", cwd: "/elsewhere" }, legacyWorktree)).toBe(false);
    expect(legacyWorktreeWriteBlocked({ a: legacy }, { threadId: "gone", cwd: "/wt", machine: remote }, legacyWorktree)).toBe(false);
  });

  it("sends a remote write to the card's raw id and machine, and throws when the machine is unknown", async () => {
    const key = threadKey("raw-1", { nodeId: "node-b" });
    const { port, calls } = fakePort({ [key]: card({ id: "raw-1", machine: remote, engine: { cwd: "/w" } }) });
    const ws = createWorkspaceCommands(port);
    await ws.workspaceWriteFile({ threadId: key, cwd: "/w", relativePath: "a", contents: "x" } as never);
    expect(calls[0]?.body).toEqual({ type: "workspace_write_file", threadId: "raw-1", cwd: "/w", relativePath: "a", contents: "x", machine: remote });
    expect(() => ws.workspaceWriteFile({ threadId: threadKey("raw-2", { nodeId: "node-c" }), cwd: "/w", relativePath: "a", contents: "x" } as never)).toThrow(
      "Remote machine is unavailable.",
    );
  });
});

describe("terminal input", () => {
  it("splits input into chunks without cutting a surrogate pair", () => {
    const pair = "\u{1F600}";
    const data = "a".repeat(TERMINAL_INPUT_CHUNK_UNITS - 1) + pair + "b";
    const chunks = splitTerminalInput(data, TERMINAL_INPUT_CHUNK_UNITS);
    expect(chunks.map((c) => c.length)).toEqual([TERMINAL_INPUT_CHUNK_UNITS - 1, 3]);
    expect(chunks.join("")).toBe(data);
    expect(splitTerminalInput("abcde", 2)).toEqual(["ab", "cd", "e"]);
  });

  function inputPort() {
    const sent: TerminalInputFrame[] = [];
    const yields: Array<() => void> = [];
    const queues = new Map<string, TerminalInputQueue>();
    const port = {
      queues,
      send: (frame: TerminalInputFrame) => { sent.push(frame); },
      yieldToEventLoop: () => new Promise<void>((resolve) => { yields.push(resolve); }),
    };
    return { port, sent, yields, queues };
  }

  it("sends short input at once with the terminal's scope", async () => {
    const { port, sent, queues } = inputPort();
    await writeTerminalInput(port, "x", "ls\r", { machine: remote });
    expect(sent).toEqual([{ type: "terminal_input", terminalId: "x", data: "ls\r", machine: remote }]);
    expect(queues.size).toBe(0);
  });

  it("yields after every eight chunks and keeps later writes behind earlier ones", async () => {
    const { port, sent, yields, queues } = inputPort();
    const big = "a".repeat(TERMINAL_INPUT_CHUNK_UNITS * 9);
    const first = writeTerminalInput(port, "x", big, {});
    const second = writeTerminalInput(port, "x", "tail", {});
    await Promise.resolve();
    await Promise.resolve();
    expect(sent.length).toBe(8);
    expect(yields.length).toBe(1);
    yields[0]?.();
    await first;
    await second;
    expect(sent.map((f) => f.data.length)).toEqual([...Array(9).fill(TERMINAL_INPUT_CHUNK_UNITS), 4]);
    expect(queues.size).toBe(0);
  });

  it("refuses input past the queue cap and stops a write whose queue was dropped", async () => {
    const { port, yields, queues } = inputPort();
    const big = "a".repeat(TERMINAL_INPUT_CHUNK_UNITS * 9);
    const first = writeTerminalInput(port, "x", big, {});
    await expect(writeTerminalInput(port, "x", "b".repeat(TERMINAL_INPUT_MAX_QUEUED_UNITS), {})).rejects.toThrow("Too much terminal input is queued.");
    await Promise.resolve();
    await Promise.resolve();
    queues.delete("x");
    yields[0]?.();
    await expect(first).rejects.toThrow("Terminal input was interrupted.");
  });

  it("ends quietly when the dropped queue overflowed", async () => {
    const { port, yields, queues } = inputPort();
    const first = writeTerminalInput(port, "x", "a".repeat(TERMINAL_INPUT_CHUNK_UNITS * 9), {});
    await Promise.resolve();
    await Promise.resolve();
    const queue = queues.get("x");
    if (queue) queue.overflowed = true;
    queues.delete("x");
    yields[0]?.();
    await expect(first).resolves.toBeUndefined();
  });
});
