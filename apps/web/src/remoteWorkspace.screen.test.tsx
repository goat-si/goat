// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostClient } from "./host/client";
import { HostProvider } from "./host/HostProvider";
import { memoryStorage } from "./host/outbox";
import { threadKey } from "./host/threadIdentity";
import type { ConnectionState, Transport } from "./host/transport";
import type { ClientFrame, HostFrame, ThreadCard } from "./host/wire";
import { installWorkspaceRestorePort } from "./workspaceRestore";
import { WorkspaceRestoreBanner } from "./WorkspaceRestoreBanner";
import { WorktreeHandoff } from "./threads/WorktreeHandoff";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const machine = { nodeId: "studio", name: "Studio" };
const key = threadKey("same", machine);
const card = (remote: boolean) => ({ id: "same", kind: "user", title: "thread", projectId: null, botId: null, parent: null,
  ...(remote ? { machine } : {}), engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" },
  workspace: { mode: "worktree", root: "/repo", worktreePath: "/repo/missing", branch: "topic", baseRef: "main", managed: true, preparation: null },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", latestRunCompletedAt: null, children: { running: 0, total: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: "2026-01-01T00:00:00Z", epoch: "e1", appliedSeq: 1, cardSeq: 1 } as ThreadCard);
class RecordingTransport implements Transport {
  state: ConnectionState = "open"; sent: ClientFrame[] = []; callbacks = new Set<(f: HostFrame) => void>(); refuseOwner = false;
  send(frame: ClientFrame) {
    this.sent.push(frame);
    if (!("reqId" in frame) || !["get_thread_workspace_status", "restore_thread_workspace", "handoff_worktree"].includes(frame.type)) return;
    queueMicrotask(() => {
      const value = frame.type === "get_thread_workspace_status" ? { threadWorkspaceStatus: { threadId: "same", state: "missing", worktreePath: "/repo/missing", branch: "topic", snapshot: null, recreatable: true } } : frame.type === "restore_thread_workspace" ? { threadWorkspaceRestore: { threadId: "same", worktreePath: "/repo/missing", branch: "topic", headSha: "abc", restoredFrom: "branch", setupScript: "none" } } : { worktreeHandoff: { worktreePath: "/repo/feature", branch: "feature", baseRef: "main", startedFromOrigin: false, setupScript: { status: "no-script" }, continuation: { status: "not-requested" }, note: null } };
      this.emit({ type: "command_result", reqId: frame.reqId, ...(this.refuseOwner ? { ok: false, error: { code: "failed_precondition", reason: "remote_outdated", message: "Update GOAT 2 on Studio", retryable: false } } : { ok: true, value }) } as HostFrame);
    });
  }
  onFrame(cb: (f: HostFrame) => void) { this.callbacks.add(cb); return () => this.callbacks.delete(cb); }
  onState() { return () => {}; } emit(f: HostFrame) { for (const cb of this.callbacks) cb(f); } close() {}
}
function connected(supported: boolean) {
  const transport = new RecordingTransport(); const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const cards = transport.sent.find(f => f.type === "subscribe_cards"); const status = transport.sent.find(f => f.type === "subscribe_host_status");
  if (!cards || cards.type !== "subscribe_cards" || !status || status.type !== "subscribe_host_status") throw new Error("missing subscriptions");
  transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: 0 } });
  transport.emit({ type: "card_changed", subId: cards.subId, card: card(false) }); transport.emit({ type: "card_changed", subId: cards.subId, card: card(true) });
  transport.emit({ type: "host_status", subId: status.subId, remoteThreadWorkspace: supported } as HostFrame);
  installWorkspaceRestorePort({ status: id => client.getThreadWorkspaceStatus(id), restore: (id, mode) => client.restoreThreadWorkspace(id, mode) });
  return { client, transport };
}
afterEach(() => installWorkspaceRestorePort(null));
function inputValue(input: HTMLInputElement, value: string) { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value); input.dispatchEvent(new Event("input", { bubbles: true })); }
/** The handoff is a thread details row; its branch form opens under it. */
async function openHandoff(node: HTMLElement) { await act(async () => node.querySelector<HTMLButtonElement>("[data-worktree-handoff-row]")!.click()); }
function actions(transport: RecordingTransport) { return transport.sent.filter(f => ["get_thread_workspace_status", "restore_thread_workspace", "change_thread_workspace", "handoff_worktree"].includes(f.type)); }

it("reads and restores the remote worktree and hands it off despite a colliding local id", async () => {
  const { client, transport } = connected(true); const node = document.createElement("div"); document.body.append(node); const root = createRoot(node);
  try {
    const complete = vi.fn();
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><WorkspaceRestoreBanner threadId={key} worktreePath="/repo/missing" runKey="idle" /><WorktreeHandoff threadId={key} command={body => client.command(body)} onComplete={complete} /></HostProvider>));
    await vi.waitFor(() => expect(node.textContent).toContain("Recreate"));
    await act(async () => [...node.querySelectorAll("button")].find(b => b.textContent === "Recreate")!.click());
    await vi.waitFor(() => expect(actions(transport).some(f => f.type === "restore_thread_workspace")).toBe(true));
    await openHandoff(node);
    await act(async () => inputValue(node.querySelector("input")!, "feature"));
    await act(async () => { node.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    await vi.waitFor(() => expect(complete).toHaveBeenCalledOnce());
    for (const type of ["get_thread_workspace_status", "restore_thread_workspace", "handoff_worktree"]) expect(actions(transport).find(f => f.type === type)).toMatchObject({ threadId: "same", machine });
    expect(actions(transport).find(f => f.type === "handoff_worktree")).toMatchObject({ branch: "feature" });
  } finally { await act(async () => root.unmount()); node.remove(); client.close(); }
});
it("sends nothing to an old connected host and shows refusal, then shows the old owner's refusal", async () => {
  const { client, transport } = connected(false); const node = document.createElement("div"); document.body.append(node); const root = createRoot(node);
  try {
    await act(async () => root.render(<WorktreeHandoff threadId={key} command={body => client.command(body)} onComplete={() => {}} />));
    await openHandoff(node);
    await act(async () => inputValue(node.querySelector("input")!, "feature"));
    const submit = () => node.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await act(async () => { submit(); }); expect(node.querySelector('[role="alert"]')?.textContent).toContain("Studio"); expect(actions(transport)).toHaveLength(0);
    const status = transport.sent.find(f => f.type === "subscribe_host_status"); if (!status || status.type !== "subscribe_host_status") throw new Error("missing status");
    transport.emit({ type: "host_status", subId: status.subId, remoteThreadWorkspace: true } as HostFrame); transport.refuseOwner = true;
    await act(async () => { submit(); }); await vi.waitFor(() => expect(node.querySelector('[role="alert"]')?.textContent).toContain("Update GOAT 2 on Studio"));
    expect(actions(transport)).toMatchObject([{ type: "handoff_worktree", threadId: "same", machine }]);
  } finally { await act(async () => root.unmount()); node.remove(); client.close(); }
});
