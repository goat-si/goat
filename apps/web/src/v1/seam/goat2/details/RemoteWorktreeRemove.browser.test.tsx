import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client";
import { memoryStorage } from "../../../../host/outbox";
import { demoWorld } from "../../../../host/demoWorld";
import { threadKey } from "../../../../host/threadIdentity";
import type { ConnectionState, Transport } from "../../../../host/transport";
import { V1Boundary } from "../../V1Boundary";
import { RemoteWorktreeRemove } from "./RemoteWorktreeRemove";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const machine = { nodeId: "studio", name: "Studio" };
class RecordingTransport implements Transport {
  private readonly message: string;
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private listeners = new Set<(frame: HostFrame) => void>();
  constructor(message: string) {
    this.message = message;
  }
  send(frame: ClientFrame) {
    this.sent.push(frame);
    if (frame.type === "remove_worktree") queueMicrotask(() => this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason: "busy", message: this.message, retryable: false } } as HostFrame));
  }
  onFrame(cb: (frame: HostFrame) => void) { this.listeners.add(cb); return () => { this.listeners.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { for (const cb of this.listeners) cb(frame); }
  close() {}
}

for (const scenario of ["old-connected", "old-owner", "owner-refusal"] as const) it(`${scenario}: confirmed removal targets the owner and cancellation sends nothing`, async () => {
  const current = scenario !== "old-connected";
  const ownerMessage = scenario === "old-owner" ? "Update GOAT 2 on Studio" : "Owner refused removal";
  const transport = new RecordingTransport(ownerMessage);
  const base = Object.values(demoWorld().threads)[0]!.card;
  const local = { ...base, id: "shared-id" };
  const remote = { ...local, machine };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { [local.id]: local, [threadKey(remote.id, machine)]: remote }, bots: {}, lines: {} }), save: () => {} }, demo: "test" });
  const status = transport.sent.find(frame => frame.type === "subscribe_host_status");
  if (!status || status.type !== "subscribe_host_status") throw new Error("missing status subscription");
  transport.emit({ type: "host_status", subId: status.subId, remoteRemoveWorktree: current } as HostFrame);
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const sends = () => transport.sent.filter(frame => frame.type === "remove_worktree");
  try {
    await act(async () => root.render(<V1Boundary><RemoteWorktreeRemove client={client} threadId="shared-id" machine={machine} path="/remote/tree">{({ action, notice }) => <>{action}{notice}</>}</RemoteWorktreeRemove></V1Boundary>));
    await userEvent.click(page.getByRole("button", { name: "Remove worktree", exact: true }));
    await expect.element(page.getByRole("alertdialog")).toBeVisible();
    expect(sends()).toHaveLength(0);
    await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }));
    expect(sends()).toHaveLength(0);
    await userEvent.click(page.getByRole("button", { name: "Remove worktree", exact: true }));
    await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove", exact: true }));
    await expect.poll(() => host.textContent).toContain(current ? ownerMessage : "Update GOAT 2");
    if (current) {
      expect(sends()).toHaveLength(1);
      expect(sends()[0]).toMatchObject({ threadId: "shared-id", machine });
      expect(sends()[0]).not.toHaveProperty("path");
      expect(sends()[0]).not.toHaveProperty("force");
      expect(sends()[0]).not.toHaveProperty("deleteBranch");
      expect(sends()[0]).not.toHaveProperty("deleteUnsavedBranch");
    } else expect(sends()).toHaveLength(0);
  } finally { await act(async () => root.unmount()); host.remove(); client.close(); }
});
