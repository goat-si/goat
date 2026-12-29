import type { MachineRef } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  createForgeCommands,
  remoteGitStatusResult,
  type CommandDispatchOptions,
  type ForgeCommandPort,
  type HostCommandBody,
} from "./forgeCommands.ts";
import type { CommandResult } from "./wire.ts";

const remote: MachineRef = { nodeId: "node-b", name: "Studio" };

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
  it("scopes panel reads and writes to the remote thread and marks only the read read-only", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    const target = { cwd: "/r", threadId: ":remote:t", pullRequest: { host: "github.com", repository: "o/r", number: 7 } };
    await forge.pullRequestGet(target, "read");
    await forge.pullRequestComment({ ...target, input: { body: "ok" } }, "write");
    const scope = { cwd: "/r", threadId: "raw-t", machine: remote, pullRequest: target.pullRequest };
    expect(calls).toEqual([
      { kind: "command", id: "read", body: { type: "pull_request_get", ...scope }, options: { readOnly: true } },
      { kind: "command", id: "write", body: { type: "pull_request_comment", ...scope, input: { body: "ok" } }, options: undefined },
    ]);
  });

  it("gives every command a fresh client request id when the caller passes none", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    await forge.pullRequestList({ cwd: "/r" } as never);
    await forge.mcpAppRequest({ threadId: "t" } as never);
    expect(calls.map((c) => c.id)).toEqual(["id-1", "id-2"]);
  });

  it("sends issue_write with its computed read-only flag", async () => {
    const { port, calls } = fakePort();
    const forge = createForgeCommands(port);
    await forge.issueWrite({ cwd: "/r", issue: { number: 1 }, input: { kind: "capabilities" } } as never, "c");
    await forge.issueWrite({ cwd: "/r", issue: { number: 1 }, input: { kind: "candidates" } } as never, "a");
    await forge.issueWrite({ cwd: "/r", issue: { number: 1 }, input: { kind: "comment" } } as never, "b");
    expect(calls.map((c) => c.options)).toEqual([{ readOnly: true }, { readOnly: true }, { readOnly: false }]);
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
