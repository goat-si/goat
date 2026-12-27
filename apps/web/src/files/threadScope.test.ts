import { describe, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { appAtomRegistry } from "../rpc/atomRegistry.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { projectEnvironment } from "../state/projects.ts";
import { setGoat2FilesClient } from "./hostFiles.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { demoWorld } from "../host/demoWorld.ts";

describe("thread workspace saves", () => {
  it("sends the remote machine when a local thread has the same ID", async () => {
    const sent: ClientFrame[] = [];
    let onFrame: ((frame: HostFrame) => void) | undefined;
    let onState: ((state: ConnectionState) => void) | undefined;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
        if (frame.type === "workspace_write_file") queueMicrotask(() => onFrame?.({
          type: "command_result", reqId: frame.reqId, ok: true,
          value: { workspaceFileWritten: { relativePath: frame.relativePath, version: "v2" } },
        }));
      },
      onFrame(cb) { onFrame = cb; return () => { onFrame = undefined; }; },
      onState(cb) { onState = cb; return () => { onState = undefined; }; },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    setGoat2FilesClient(client);
    try {
      onState?.("open");
      const statusSub = sent.find((frame) => frame.type === "subscribe_host_status");
      if (statusSub && statusSub.type === "subscribe_host_status") {
        onFrame?.({ type: "host_status", subId: statusSub.subId, remotePanels: true } as HostFrame);
      }
      const subscription = sent.find((frame) => frame.type === "subscribe_cards");
      if (!subscription || subscription.type !== "subscribe_cards") throw new Error("missing cards subscription");
      const card = demoWorld().threads["t-main"]!.card;
      const machine = { nodeId: "remote-node", name: "Remote" };
      onFrame?.({ type: "card_changed", subId: subscription.subId, card });
      onFrame?.({ type: "card_changed", subId: subscription.subId, card: { ...card, machine } });
      onFrame?.({ type: "cards_caught_up", subId: subscription.subId, cursor: { epoch: "e1", cardSeq: card.cardSeq } });
      expect(client.getSnapshot().state.cards[threadKey(card.id, machine)]?.machine).toEqual(machine);
      const result = await projectEnvironment.writeFile.run(appAtomRegistry, {
        environmentId: GOAT2_ENVIRONMENT_ID,
        input: { cwd: "/repo", relativePath: "plan.md", contents: "saved", threadId: threadKey(card.id, machine) as import("@goat2/contracts").ThreadId },
      });
      expect(result._tag, JSON.stringify(result)).toBe("Success");
      const writes = sent.filter((frame) => frame.type === "workspace_write_file");
      expect(writes).toHaveLength(1);
      expect(writes[0]).toMatchObject({ threadId: card.id, machine, relativePath: "plan.md" });
    } finally {
      setGoat2FilesClient(null);
      client.close();
    }
  });
  it.each([false, true])("sends thread identity regardless of host capability (%s)", async (supported) => {
    const sent: ClientFrame[] = [];
    let onFrame: ((frame: HostFrame) => void) | undefined;
    let onState: ((state: ConnectionState) => void) | undefined;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
        if (frame.type === "workspace_write_file") queueMicrotask(() => onFrame?.({
          type: "command_result", reqId: frame.reqId, ok: true,
          value: { workspaceFileWritten: { relativePath: frame.relativePath, version: "v2" } },
        }));
      },
      onFrame(cb) { onFrame = cb; return () => { onFrame = undefined; }; },
      onState(cb) { onState = cb; return () => { onState = undefined; }; },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    setGoat2FilesClient(client);
    try {
      onState?.("open");
      const subscription = sent.find((frame) => frame.type === "subscribe_host_status");
      if (!subscription || subscription.type !== "subscribe_host_status") throw new Error("missing status subscription");
      onFrame?.({
        type: "host_status",
        subId: subscription.subId,
        remotePanels: true,
        ...(supported ? { workspaceFilesThreadScope: true } : {}),
      } as HostFrame);
      const localResult = await projectEnvironment.writeFile.run(appAtomRegistry, {
        environmentId: GOAT2_ENVIRONMENT_ID,
        input: { cwd: "/repo", relativePath: "plan.md", contents: "saved", threadId: "thread-1" as import("@goat2/contracts").ThreadId },
      });
      expect(localResult._tag).toBe("Success");
      const localWrite = sent.find((frame) => frame.type === "workspace_write_file");
      expect(localWrite).toMatchObject({ type: "workspace_write_file", cwd: "/repo", relativePath: "plan.md", contents: "saved" });
      expect(localWrite && "threadId" in localWrite ? localWrite.threadId : undefined).toBe("thread-1");
      expect(localWrite && "machine" in localWrite ? localWrite.machine : undefined).toBeUndefined();

      // Remote writes ALWAYS carry threadId and machine regardless of workspaceFilesThreadScope.
      const remoteResult = await projectEnvironment.writeFile.run(appAtomRegistry, {
        environmentId: GOAT2_ENVIRONMENT_ID,
        input: { cwd: "/repo", relativePath: "remote.md", contents: "saved-remote", threadId: "thread-remote" as import("@goat2/contracts").ThreadId, machine: { nodeId: "node-1", name: "host" } },
      });
      expect(remoteResult._tag).toBe("Success");
      const remoteWrite = sent.filter((frame) => frame.type === "workspace_write_file").at(-1);
      expect(remoteWrite).toMatchObject({
        type: "workspace_write_file",
        cwd: "/repo",
        relativePath: "remote.md",
        contents: "saved-remote",
        threadId: "thread-remote",
        machine: { nodeId: "node-1", name: "host" },
      });
      if (supported) {
        onState?.("closed");
        onState?.("open");
        const afterReconnect = await projectEnvironment.writeFile.run(appAtomRegistry, {
          environmentId: GOAT2_ENVIRONMENT_ID,
          input: { cwd: "/repo", relativePath: "plan.md", contents: "again", threadId: "thread-1" as import("@goat2/contracts").ThreadId },
        });
        expect(afterReconnect._tag).toBe("Success");
        const writes = sent.filter((frame) => frame.type === "workspace_write_file");
        expect(writes.at(-1)).toHaveProperty("threadId", "thread-1");
      }
    } finally {
      setGoat2FilesClient(null);
      client.close();
    }
  });
});
