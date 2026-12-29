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
