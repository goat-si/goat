import type { MachineRef, PullRequestRef } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  FORGE_PANEL_COMMANDS,
  createForgeCommands,
  dispatchCommand,
  issueWriteIsReadOnly,
  panelCommandBody,
  remoteGitStatusResult,
  type CommandDispatchOptions,
  type ForgeCommandPort,
  type HostCommandBody,
} from "./forgeCommands.ts";
import type { CommandResult } from "./wire.ts";

const remote: MachineRef = { nodeId: "node-b", name: "Studio" };
const pr: PullRequestRef = { number: 7 } as PullRequestRef;

type Call = { kind: "command" | "tracked"; body: HostCommandBody; id: string | undefined; options: CommandDispatchOptions | undefined };

function fakePort(answer: (body: HostCommandBody) => CommandResult = () => ({ type: "command_result", reqId: "r", ok: true })) {
  const calls: Call[] = [];
  let ids = 0;
  const port: ForgeCommandPort = {
    sendCommand: (body, id, options) => {
      calls.push({ kind: "command", body, id, options });
      return Promise.resolve(answer(body));
    },
    trackedMutation: (body, id, options) => {
      calls.push({ kind: "tracked", body, id, options });
      return Promise.resolve(answer(body));
    },
    newId: () => "id-" + ++ids,
    // A ":remote:" key and an explicit machine resolve to the remote raw id; anything else stays local.
    resolveThreadTarget: (threadId, machine) =>
      threadId.startsWith(":remote:") || machine ? { threadId: "raw-" + threadId.replace(":remote:", ""), machine: machine ?? remote } : { threadId },
    panelThreadFields: (threadId, machine) =>
      threadId ? (threadId.startsWith(":remote:") || machine ? { threadId: "raw-" + threadId.replace(":remote:", ""), machine: machine ?? remote } : { threadId }) : machine ? { machine } : {},
    remoteGitStatusTimeoutMs: () => 40_000,
  };
  return { port, calls };
}

describe("forge command builders", () => {
  it("builds a panel command from its named fields and the resolved thread scope", () => {
    expect(panelCommandBody("pull_request_get", { cwd: "/r", pullRequest: pr, threadId: "t1" }, { threadId: "raw", machine: remote })).toEqual({
      type: "pull_request_get",
      cwd: "/r",
      pullRequest: pr,
      threadId: "raw",
      machine: remote,
    });
    expect(panelCommandBody("git_pull", { cwd: "/r", machine: remote }, {})).toEqual({ type: "git_pull", cwd: "/r" });
  });

  it("marks reads read-only and leaves writes with no options, for every panel command", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    for (const [name, spec] of Object.entries(FORGE_PANEL_COMMANDS)) {
      calls.length = 0;
      await (forge[name as keyof typeof FORGE_PANEL_COMMANDS] as (input: object, id?: string) => Promise<CommandResult>)({ cwd: "/r", threadId: ":remote:t" }, "cid");
      expect(calls).toEqual([
        {
          kind: "command",
          body: { type: spec.type, cwd: "/r", threadId: "raw-t", machine: remote },
          id: "cid",
          options: "readOnly" in spec ? { readOnly: true } : undefined,
        },
      ]);
    }
    expect(FORGE_PANEL_COMMANDS.pullRequestGet).toEqual({ type: "pull_request_get", readOnly: true });
    expect(FORGE_PANEL_COMMANDS.pullRequestComment).toEqual({ type: "pull_request_comment" });
  });

  it("gives every command a fresh client request id when the caller passes none", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    await forge.pullRequestList({ cwd: "/r" } as never);
    await forge.mcpAppRequest({ threadId: "t" } as never);
    expect(calls.map((c) => c.id)).toEqual(["id-1", "id-2"]);
  });

  it("only reads for issue_write capabilities and candidates", () => {
    expect(issueWriteIsReadOnly({ kind: "capabilities" } as never)).toBe(true);
    expect(issueWriteIsReadOnly({ kind: "candidates" } as never)).toBe(true);
    expect(issueWriteIsReadOnly({ kind: "comment" } as never)).toBe(false);
  });

  it("sends issue_write with its computed read-only flag", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    await forge.issueWrite({ cwd: "/r", issue: { number: 1 }, input: { kind: "candidates" } } as never, "a");
    await forge.issueWrite({ cwd: "/r", issue: { number: 1 }, input: { kind: "comment" } } as never, "b");
    expect(calls.map((c) => c.options)).toEqual([{ readOnly: true }, { readOnly: false }]);
  });
});

describe("git status", () => {
  it("retains a local read while connected unless told otherwise", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    await forge.gitStatus({ cwd: "/r", threadId: "t" } as never, "a");
    await forge.gitStatus({ cwd: "/r" } as never, "b", { timeoutMs: 5, retainWhileConnected: false });
    expect(calls.map((c) => [c.body, c.options])).toEqual([
      [{ type: "git_status", cwd: "/r", threadId: "t" }, { readOnly: true, retainWhileConnected: true }],
      [{ type: "git_status", cwd: "/r" }, { readOnly: true, retainWhileConnected: false, timeoutMs: 5 }],
    ]);
  });

  it("bounds a remote read and names the machine when it does not answer in time", async () => {
    const noAnswer: CommandResult = {
      type: "command_result",
      reqId: "r",
      ok: false,
      error: { code: "unavailable", reason: "no_answer", message: "timed out", retryable: true },
    };
    const { port, calls } = fakePort(() => noAnswer);
    const forge = createForgeCommands(port);
    const result = await forge.gitStatus({ cwd: "/r", threadId: ":remote:t" } as never, "a");
    expect(calls[0]?.options).toEqual({ readOnly: true, retainWhileConnected: false, timeoutMs: 40_000 });
    expect(result.error).toEqual({ code: "unavailable", reason: "remote_unreachable", message: "Studio did not answer in 40 s.", retryable: false });
  });

  it("keeps any other remote answer as the host sent it and falls back to the node id for a blank name", () => {
    const ok: CommandResult = { type: "command_result", reqId: "r", ok: true };
    expect(remoteGitStatusResult(ok, remote, 1000)).toBe(ok);
    const denied: CommandResult = { type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "denied", message: "no", retryable: false } };
    expect(remoteGitStatusResult(denied, remote, 1000)).toBe(denied);
    const noAnswer: CommandResult = { ...denied, error: { code: "unavailable", reason: "no_answer", message: "x", retryable: true } };
    expect(remoteGitStatusResult(noAnswer, { nodeId: "n9", name: "  " }, 1500).error?.message).toBe("n9 did not answer in 2 s.");
  });
});

describe("other forge commands", () => {
  it("runs a git action as a tracked mutation and forwards hook progress", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    const onProgress = () => {};
    await forge.gitRunAction({ cwd: "/r", action: "commit", threadId: ":remote:t" } as never, undefined, { onProgress });
    await forge.gitRunAction({ cwd: "/r", action: "commit" } as never, "x");
    expect(calls).toEqual([
      { kind: "tracked", body: { type: "git_run_action", cwd: "/r", action: "commit", threadId: "raw-t", machine: remote }, id: undefined, options: { onGitActionProgress: onProgress } },
      { kind: "tracked", body: { type: "git_run_action", cwd: "/r", action: "commit" }, id: "x", options: undefined },
    ]);
  });

  it("refreshes the upstream as a retained read", async () => {
    const { port, calls } = fakePort();
    await createForgeCommands(port).vcsRefreshUpstream({ cwd: "/r" } as never, "a", { timeoutMs: 9 });
    expect(calls[0]?.options).toEqual({ readOnly: true, retainWhileConnected: true, timeoutMs: 9 });
  });

  it("routes thread pull request links to the thread's raw id and machine", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    await forge.threadPullRequest({ threadId: ":remote:t" } as never, "a");
    await forge.linkThreadPullRequest({ threadId: "local", url: "u" } as never, "b");
    await forge.unlinkThreadPullRequest({ threadId: "local", number: 3 } as never, "c");
    expect(calls.map((c) => [c.body, c.options])).toEqual([
      [{ type: "thread_pull_request", threadId: "raw-t", machine: remote }, { readOnly: true }],
      [{ type: "link_thread_pull_request", threadId: "local", url: "u" }, undefined],
      [{ type: "unlink_thread_pull_request", threadId: "local", number: 3 }, undefined],
    ]);
  });

  it("routes a pull request watch to the thread's raw id and machine, as a write", async () => {
    const { port, calls } = fakePort();
    const pullRequest = { host: "github.com", repository: "o/r", number: 7 };
    await createForgeCommands(port).setThreadPullRequestWatch({ threadId: ":remote:t", pullRequest, watching: true } as never, "w");
    expect(calls.map((c) => [c.body, c.options])).toEqual([
      [{ type: "watch_thread_pull_request", threadId: "raw-t", machine: remote, pullRequest, watching: true }, undefined],
    ]);
  });

  it("reads forge providers with an empty scope by default", async () => {
    const { port, calls } = fakePort();
    await createForgeCommands(port).forgeProviders();
    expect(calls[0]).toMatchObject({ body: { type: "forge_providers" }, id: "id-1", options: { readOnly: true } });
  });

  it("signs in to the GitHub App on this host or another machine, reading only for status", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    await forge.forgeGithubApp("status");
    await forge.forgeGithubApp("start", "github.com", "s", remote);
    expect(calls.map((c) => [c.body, c.options])).toEqual([
      [{ type: "forge_github_app", action: "status" }, { readOnly: true }],
      [{ type: "forge_github_app", action: "start", host: "github.com", machine: remote }, { readOnly: false }],
    ]);
  });

  it("passes provider, MCP app, secret and handoff commands through unscoped", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    await forge.providerCommand({ type: "delete_provider_instance", instanceId: "p" } as never, "p1");
    await forge.answerSecretRequest({ requestId: "q", value: "v" } as never, "s1");
    await forge.handoffTakeOver({ handoffId: "h" } as never, "h1");
    expect(calls.map((c) => [c.body, c.id, c.options])).toEqual([
      [{ type: "delete_provider_instance", instanceId: "p" }, "p1", undefined],
      [{ type: "answer_secret_request", requestId: "q", value: "v" }, "s1", undefined],
      [{ type: "handoff_take_over", handoffId: "h" }, "h1", undefined],
    ]);
  });
});

describe("dispatch arity", () => {
  it("sends a command without options as (body, id) and a read with its options, as the web client always did", async () => {
    const arities: number[] = [];
    const { port } = fakePort();
    const counting: ForgeCommandPort = {
      ...port,
      sendCommand: (...args: Parameters<ForgeCommandPort["sendCommand"]>) => {
        arities.push(args.length);
        return port.sendCommand(...args);
      },
    };
    const forge = createForgeCommands(counting);
    await forge.linkThreadPullRequest({ threadId: "t", url: "u" } as never, "a");
    await forge.pullRequestComment({ cwd: "/r" } as never);
    await forge.pullRequestGet({ cwd: "/r" } as never, "b");
    expect(arities).toEqual([2, 2, 3]);
    expect(await dispatchCommand(counting, { type: "git_init", cwd: "/r" } as never)).toMatchObject({ ok: true });
    expect(arities.at(-1)).toBe(1);
  });
});
