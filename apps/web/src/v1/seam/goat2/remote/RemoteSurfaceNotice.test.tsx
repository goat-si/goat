// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { HostClient } from "../../../../host/client";
import { HostClient as RealHostClient } from "../../../../host/client";
import { FakeHost } from "../../../../host/fakeHost";
import { memoryStorage } from "../../../../host/outbox";
import { withProjectScripts } from "../../../../host/demoWorld";
import { useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { V1ThreadTerminal, V1ThreadProjectScripts } from "../V1ThreadTerminal";
import { runProjectScriptInDrawer, threadRefOf } from "../terminal/projectScriptRun";
import { openThreadTuiInDrawer } from "../terminal/tuiHandoff";
import { demoWorld } from "../../../../host/demoWorld";
import { HostProvider } from "../../../../host/HostProvider";
import { threadKey } from "../../../../host/threadIdentity";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { V1FilesSurface } from "../files/V1FilesSurface";
import { V1GitActionsControl } from "../forge/V1GitActionsControl";
import { __resetNewThreadDraftForTests, targetNewThreadMachine } from "../newThreadDraft";
import { useComposerTriggerSources } from "../composer/useComposerTriggerSources";
import { setWebLocaleForTest } from "../../../../i18n";
import { RemoteSurfaceNotice, remoteSurfaceMessage } from "./RemoteSurfaceNotice";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const machine = { nodeId: "remote-node", name: "mac-studio" };
const base = Object.values(demoWorld().threads)[0]!.card;
const card = { ...base, id: "remote-thread", machine, engine: { ...base.engine, cwd: "/repo" } };
const cards = { [threadKey(card.id, machine)]: card };
afterEach(() => { __resetNewThreadDraftForTests(); setWebLocaleForTest(null); });

it("updates the surface notice when the language changes", () => {
  const box = document.createElement("div");
  const root = createRoot(box);
  act(() => { setWebLocaleForTest("en"); root.render(<RemoteSurfaceNotice surface="Files" machine={machine} />); });
  expect(box.textContent).toBe("Files on mac-studio is not available yet, Local threads only for now");
  act(() => setWebLocaleForTest("ko"));
  expect(box.textContent).toBe("mac-studio의 파일은 아직 사용할 수 없습니다 · 현재는 로컬 스레드만 지원합니다");
  expect(remoteSurfaceMessage("Version control", { name: " ", nodeId: "remote-node" })).toContain("remote-node의 버전 관리");
  act(() => root.unmount());
});

it("does not mount local file or Git implementations for a remote card", async () => {
  const box = document.createElement("div");
  const root = createRoot(box);
  const read = vi.fn();
  const write = vi.fn();
  const gitStatus = vi.fn();
  const gitRunAction = vi.fn();
  const client = { subscribe: () => () => {}, getSnapshot: () => ({ state: { cards } }), setDocumentHidden: () => {}, workspaceList: read, workspaceRead: read, workspaceWrite: write, gitStatus, gitRunAction } as unknown as HostClient;
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
    <V1FilesSurface cwd="/repo" surfaceId="files" threadRef={scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.id))} />
    <V1GitActionsControl threadId={card.id} gitCwd="/repo" displayMode="panel" />
  </HostProvider>));
  expect(box.textContent).toContain("Files on mac-studio is not available yet, Local threads only for now");
  expect(box.textContent).toContain("Version control on mac-studio is not available yet, Local threads only for now");
  expect(read).not.toHaveBeenCalled();
  expect(write).not.toHaveBeenCalled();
  expect(gitStatus).not.toHaveBeenCalled();
  expect(gitRunAction).not.toHaveBeenCalled();
  act(() => root.unmount());
});

it("does not search local files in the remote composer's @file picker", async () => {
  const root = createRoot(document.createElement("div"));
  const search = vi.fn(async () => ({ entries: [{ path: "local.txt", kind: "file" as const }], truncated: false }));
  const pathSearchPort = { search };
  let result!: ReturnType<typeof useComposerTriggerSources>;
  function Harness() {
    result = useComposerTriggerSources({ trigger: { kind: "path", query: "file:", rangeStart: 0, rangeEnd: 6, pmFrom: 0, pmTo: 6, hasTrailingSpace: false }, cwd: "/repo", threadId: card.id, cardsOverride: cards, sideChatAvailable: false, canFork: false, pathSearchPort });
    return null;
  }
  await act(async () => { root.render(createElement(Harness)); await new Promise((resolve) => setTimeout(resolve, 120)); });
  expect(search).not.toHaveBeenCalled();
  expect(result.items).toEqual([]);
  expect(result.emptyMessage).toBe("File search on mac-studio is not available yet, Local threads only for now");
  act(() => root.unmount());
});

it("blocks Git reads for a remote new-thread draft", async () => {
  const box = document.createElement("div");
  const root = createRoot(box);
  const gitStatus = vi.fn();
  const client = { subscribe: () => () => {}, getSnapshot: () => ({ state: { cards: {} } }), setDocumentHidden: () => {}, gitStatus } as unknown as HostClient;
  targetNewThreadMachine(machine);
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1GitActionsControl draftId="goat2-new-thread" gitCwd="/repo" displayMode="panel" /></HostProvider>));
  expect(box.textContent).toContain("Version control on mac-studio is not available yet");
  expect(gitStatus).not.toHaveBeenCalled();
  act(() => root.unmount());
});

it("opens a remote terminal notice without starting a terminal or offering local project scripts", async () => {
  const world = withProjectScripts(demoWorld());
  const thread = world.threads["t-copy"]!;
  thread.card = { ...thread.card, machine };
  const cachedCards = { [threadKey(thread.card.id, machine)]: thread.card };
  const fake = new FakeHost(world, { connect: "open" });
  const client = new RealHostClient(fake, { outbox: memoryStorage(), cache: { load: () => ({ cards: cachedCards, bots: {}, lines: {} }), save: () => {} }, demo: "test" });
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  const ref = threadRefOf(thread.card.id);
  await act(async () => {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1ThreadProjectScripts threadId={thread.card.id} cwd={thread.card.engine.cwd} /><V1ThreadTerminal threadId={thread.card.id} cwd={thread.card.engine.cwd} /></HostProvider>);
    useTerminalUiStateStore.getState().setTerminalOpen(ref, true);
  });
  expect(box.textContent).toContain("Terminal on mac-studio is not available yet, Local threads only for now");
  expect(box.querySelectorAll("[data-project-scripts] button")).toHaveLength(0);
  expect(await runProjectScriptInDrawer({ client, threadId: thread.card.id, cwd: thread.card.engine.cwd, script: { name: "Local script", command: "echo local" } })).toContain("Terminal on mac-studio is not available yet");
  expect(await openThreadTuiInDrawer(client, thread.card.id)).toContain("Terminal on mac-studio is not available yet");
  expect(fake.received.filter((frame) => frame.type === "terminal_open" || frame.type === "terminal_open_tui" || frame.type === "terminal_list")).toEqual([]);
  act(() => root.unmount());
  useTerminalUiStateStore.getState().removeTerminalUiState(ref);
  client.close();
  box.remove();
});
