// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { HostClient } from "../../../host/client";
import { HostProvider } from "../../../host/HostProvider";
import { memoryStorage } from "../../../host/outbox";
import { threadKey } from "../../../host/threadIdentity";
import type { ConnectionState, Transport } from "../../../host/transport";
import type { ClientFrame, HostFrame, ThreadCard } from "../../../host/wire";
import { appAtomRegistry, AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { V1Boundary } from "../V1Boundary";
import { BranchToolbarBranchSelector } from "../../components/BranchToolbarBranchSelector";

const fixture = vi.hoisted(() => ({ shell: null as unknown }));
vi.mock("../../state/entities", async original => ({ ...await original<typeof import("../../state/entities")>(), useQuietThreadShell: () => fixture.shell, readThreadShell: () => fixture.shell, useProject: () => ({ id: "p", workspaceRoot: "/repo" }) }));
vi.mock("../../state/session", async original => ({ ...await original<typeof import("../../state/session")>(), useEnvironmentScope: () => true, readEnvironmentScope: () => true }));
vi.mock("../../state/query", async original => ({ ...await original<typeof import("../../state/query")>(), useEnvironmentQuery: () => ({ data: { workingTree: { rootPath: "/repo" }, refName: "main", refs: [] }, refresh: () => {} }) }));
vi.mock("../../state/queries", () => ({ usePaginatedBranches: () => ({ refs: [{ name: "feature", current: false, isDefault: false, isRemote: false, worktreePath: "/repo/feature" }], data: { nextCursor: null, totalCount: 1 }, isPending: false, isFetchingNextPage: false, refresh: () => {}, loadNext: () => {} }) }));
vi.mock("../../state/use-atom-command", async original => {
  const actual = await original<typeof import("../../state/use-atom-command")>();
  return { ...actual, useAtomCommand: (command: { label?: string }, options: unknown) => {
    const run = actual.useAtomCommand(command as never, options as never);
    return command.label === "environment-data:vcs:read-refs" ? async () => ({ _tag: "Success", value: { refs: [{ name: "feature", current: true, isRemote: false }] } }) : run;
  } };
});
vi.mock("../../components/BranchPicker", () => ({ BranchPicker: ({ onSelectItem }: { onSelectItem: (value: string) => void }) => <button onClick={() => onSelectItem("feature")}>Select feature worktree</button> }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const machine = { nodeId: "studio", name: "Studio" }; const key = threadKey("same", machine);
class RecordingTransport implements Transport {
  state: ConnectionState = "open"; sent: ClientFrame[] = []; listeners = new Set<(f: HostFrame) => void>();
  send(f: ClientFrame) { this.sent.push(f); if (f.type === "change_thread_workspace") queueMicrotask(() => this.emit({ type: "command_result", reqId: f.reqId, ok: true, value: {} } as HostFrame)); }
  onFrame(cb: (f: HostFrame) => void) { this.listeners.add(cb); return () => this.listeners.delete(cb); } onState() { return () => {}; } close() {} emit(f: HostFrame) { for (const cb of this.listeners) cb(f); }
}
afterEach(() => appAtomRegistry.set(timelineHostAtom, null));
it.each([true, false])("selecting a worktree uses the remote thread with workspace forwarding %s", async (supported) => {
  Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
  fixture.shell = { id: key, environmentId: GOAT2_ENVIRONMENT_ID, projectId: "p", runtime: null, branch: "main", worktreePath: null, pullRequests: [] };
  const transport = new RecordingTransport(); const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const sub = transport.sent.find(f => f.type === "subscribe_cards"); const status = transport.sent.find(f => f.type === "subscribe_host_status");
  if (!sub || sub.type !== "subscribe_cards" || !status || status.type !== "subscribe_host_status") throw new Error("missing subscriptions");
  const card = (remote: boolean) => ({ id: "same", ...(remote ? { machine } : {}), workspace: { branch: "main", worktreePath: null }, kind: "user", title: "thread", projectId: "p", botId: null, parent: null, engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" }, engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", latestRunCompletedAt: null, children: { running: 0, total: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: "2026-01-01T00:00:00Z", epoch: "e1", appliedSeq: 1, cardSeq: 1 } as ThreadCard);
  transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 0 } }); transport.emit({ type: "card_changed", subId: sub.subId, card: card(false) }); transport.emit({ type: "card_changed", subId: sub.subId, card: card(true) });
  transport.emit({ type: "host_status", subId: status.subId, remoteThreadWorkspace: supported } as HostFrame); appAtomRegistry.set(timelineHostAtom, client);
  const commands = vi.spyOn(client, "command");
  const node = document.createElement("div"); document.body.append(node); const root = createRoot(node);
  try {
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><AppAtomRegistryProvider><V1Boundary><BranchToolbarBranchSelector environmentId={GOAT2_ENVIRONMENT_ID} threadId={ThreadId.make(key)} envLocked startFromOrigin={false} onStartFromOriginChange={() => {}} /></V1Boundary></AppAtomRegistryProvider></HostProvider>));
    await act(async () => { [...node.querySelectorAll("button")].find(b => b.textContent === "Select feature worktree")!.click(); });
    await vi.waitFor(() => expect(commands).toHaveBeenCalledWith(expect.objectContaining({ type: "change_thread_workspace" })));
    if (supported) {
      expect(transport.sent.find(f => f.type === "change_thread_workspace")).toMatchObject({ threadId: "same", machine, workspaceStrategy: { type: "existing_worktree", worktreePath: "/repo/feature", branch: "feature" }, expectedWorktreePath: null, expectedBranch: "main" });
    } else {
      expect(transport.sent.some(f => f.type === "change_thread_workspace")).toBe(false);
      const index = commands.mock.calls.findIndex(([body]) => body.type === "change_thread_workspace");
      expect(await commands.mock.results[index]?.value).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    }
  } finally { await act(async () => root.unmount()); node.remove(); client.close(); }
});
