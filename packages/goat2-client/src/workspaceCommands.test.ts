import type { MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import type { CommandDispatchOptions, HostCommandBody } from "./forgeCommands.ts";
import { threadKey } from "./threadIdentity.ts";
import type { CommandResult } from "./wire.ts";
import {
  TERMINAL_INPUT_CHUNK_UNITS,
  TERMINAL_INPUT_MAX_QUEUED_UNITS,
  workspaceValueAnswer,
  createWorkspaceCommands,
  legacyWorktreeWriteBlocked,
  searchThreadsBody,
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
  it("scopes reads to the resolved workspace scope and bounds git status by the VCS timeout", async () => {
    const { port, calls } = fakePort();
    const ws = createWorkspaceCommands(port);
    await ws.workspaceListEntries("/r", "src", { threadId: "t", machine: remote });
    await ws.workspaceGitStatus("/r");
    await ws.workspaceAssetUrl("/r", "a.png");
    await ws.workspaceReadFile({ cwd: "/r", relativePath: "a.ts", machine: remote } as never);
    expect(calls).toEqual([
      { body: { type: "workspace_list_entries", cwd: "/r", directoryPath: "src", threadId: "t", machine: remote }, id: undefined, options: undefined },
      { body: { type: "workspace_git_status", cwd: "/r" }, id: undefined, options: { readOnly: true, timeoutMs: 30_000 } },
      { body: { type: "workspace_asset_url", cwd: "/r", relativePath: "a.png" }, id: undefined, options: undefined },
      { body: { type: "workspace_read_file", cwd: "/r", relativePath: "a.ts", machine: remote }, id: undefined, options: undefined },
    ]);
  });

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

describe("answers", () => {
  it("reads the named command value or the host's error, else a clear internal error", () => {
    const refs = { isRepo: true } as never;
    expect(workspaceValueAnswer(ok({ listRefs: refs } as never), "listRefs", "list_refs without refs")).toEqual({ ok: true, value: refs });
    const error = { code: "unavailable" as const, reason: "denied", message: "no", retryable: false };
    expect(workspaceValueAnswer({ type: "command_result", reqId: "r", ok: false, error }, "listRefs", "x")).toEqual({ ok: false, error });
    expect(workspaceValueAnswer(ok(), "threadLocation", "locate_thread without a location")).toEqual({
      ok: false,
      error: { code: "internal", reason: "internal", message: "The host answered locate_thread without a location.", retryable: false },
    });
  });

  it("builds search_threads from its named fields only", () => {
    expect(searchThreadsBody({ query: "q", limit: 5, projectId: "dropped" } as never)).toEqual({ type: "search_threads", query: "q", limit: 5 });
    // W4-1: the scope, message filters, hits per thread and context reach the host.
    expect(
      searchThreadsBody({
        query: "sha",
        scope: "subtree",
        threadId: "t1",
        since: "2026-12-01",
        until: "2026-12-08",
        roles: ["user"],
        hitsPerThread: 5,
        contextMessages: 1,
      }),
    ).toEqual({
      type: "search_threads",
      query: "sha",
      scope: "subtree",
      threadId: "t1",
      since: "2026-12-01",
      until: "2026-12-08",
      roles: ["user"],
      hitsPerThread: 5,
      contextMessages: 1,
    });
  });

  it("answers list_refs, search_threads and locate_thread through the dispatcher", async () => {
    const { port, calls } = fakePort({}, (body) =>
      body.type === "list_refs" ? ok({ listRefs: { isRepo: false } } as never) : body.type === "locate_thread" ? ok({ threadLocation: { nodeId: "n" } } as never) : ok(),
    );
    const ws = createWorkspaceCommands(port);
    expect(await ws.listRefs({ cwd: "/r", threadId: "t" } as never, { retainWhileConnected: true })).toEqual({ ok: true, value: { isRepo: false } });
    expect(calls[0]?.options).toEqual({ readOnly: true, timeoutMs: 30_000, retainWhileConnected: true });
    expect((await ws.searchThreads({ query: "q" } as never)).ok).toBe(false);
    expect(await ws.locateThread("t9")).toEqual({ ok: true, value: { nodeId: "n" } });
  });
});

describe("terminal commands", () => {
  it("records the scope of listed and restarted remote terminals and forgets a closed one", async () => {
    const { port, recorded, forgotten } = fakePort({}, (body) =>
      body.type === "terminal_list"
        ? ok({ terminals: [{ terminalId: "x1" }] } as never)
        : body.type === "terminal_restart"
          ? ok({ terminal: { terminalId: "x2", threadId: "t" } } as never)
          : ok(),
    );
    const ws = createWorkspaceCommands(port);
    await ws.terminalList("t", { machine: remote });
    await ws.terminalRestart("x1", { cols: 80, rows: 24 }, { threadId: "t", machine: remote });
    await ws.terminalRestart("x1", { cols: 80, rows: 24 });
    await ws.terminalClose("x2");
    expect(recorded).toEqual([
      ["x1", { threadId: "t", machine: remote }],
      ["x2", { threadId: "t", machine: remote }],
    ]);
    expect(forgotten).toEqual(["x2"]);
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

describe("dispatch arity", () => {
  it("sends workspace and terminal commands without an id, as the web client always did", async () => {
    const arities: number[] = [];
    const { port } = fakePort();
    const ws = createWorkspaceCommands({
      ...port,
      sendCommand: (...args: Parameters<WorkspaceCommandPort["sendCommand"]>) => {
        arities.push(args.length);
        return port.sendCommand(...args);
      },
    });
    await ws.workspaceAssetUrl("/r", "a.png");
    await ws.terminalClear("x");
    await ws.workspaceGitStatus("/r");
    expect(arities).toEqual([1, 1, 3]);
  });
});
