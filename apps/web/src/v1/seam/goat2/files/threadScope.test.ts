import { describe, expect, it } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { appAtomRegistry } from "../../../rpc/atomRegistry.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { projectEnvironment } from "../../state/projects.ts";
import { setGoat2FilesClient } from "./hostFiles.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";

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
      const subscription = sent.find((frame) => frame.type === "subscribe_cards");
      if (!subscription || subscription.type !== "subscribe_cards") throw new Error("missing cards subscription");
      const card = demoWorld().threads["t-main"]!.card;
      const machine = { nodeId: "remote-node", name: "Remote" };
      onFrame?.({ type: "card_changed", subId: subscription.subId, card });
      onFrame?.({ type: "card_changed", subId: subscription.subId, card: { ...card, machine } });
      expect(client.getSnapshot().state.cards[threadKey(card.id, machine)]?.machine).toEqual(machine);
      const result = await projectEnvironment.writeFile.run(appAtomRegistry, {
        environmentId: GOAT2_ENVIRONMENT_ID,
        input: { cwd: "/repo", relativePath: "plan.md", contents: "saved", threadId: threadKey(card.id, machine) },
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
      onFrame?.({ type: "host_status", subId: subscription.subId, ...(supported ? { workspaceFilesThreadScope: true } : {}) } as HostFrame);
      const result = await projectEnvironment.writeFile.run(appAtomRegistry, {
        environmentId: GOAT2_ENVIRONMENT_ID,
        input: { cwd: "/repo", relativePath: "plan.md", contents: "saved", threadId: "thread-1", machine: { nodeId: "node-1", name: "host" } },
      });
      expect(result._tag).toBe("Success");
      const write = sent.find((frame) => frame.type === "workspace_write_file");
      expect(write).toMatchObject({ type: "workspace_write_file", cwd: "/repo", relativePath: "plan.md", contents: "saved" });
      expect(write && "threadId" in write ? write.threadId : undefined).toBe("thread-1");
      expect(write && "machine" in write ? write.machine : undefined).toEqual({ nodeId: "node-1", name: "host" });
      if (supported) {
        onState?.("closed");
        onState?.("open");
        const afterReconnect = await projectEnvironment.writeFile.run(appAtomRegistry, {
          environmentId: GOAT2_ENVIRONMENT_ID,
          input: { cwd: "/repo", relativePath: "plan.md", contents: "again", threadId: "thread-1" },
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
