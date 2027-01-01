import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, TerminalSummary } from "../host/wire.ts";
import { ensureLocalApi } from "../localApi.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { installTerminalHost } from "../state/terminal";
import { threadTerminals } from "../state/threadTerminals";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { terminalSurfaceCloses } from "./terminalSurfaceClose";

// Final review of a771557f, finding 2: a terminal_close that fails while its tab closes must not leave the terminal
// running where nothing draws it.

function host() {
  const sent: ClientFrame[] = [];
  const receivers = new Set<(frame: HostFrame) => void>();
  const transport: Transport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame(receive) {
      receivers.add(receive);
      return () => { receivers.delete(receive); };
    },
    onState: () => () => {},
    close: () => {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const emit = (frame: HostFrame) => { for (const receive of receivers) receive(frame); };
  return { client, sent, emit, removeHost: installTerminalHost(client) };
}

const summary = (threadId: string, terminalId: string): TerminalSummary => ({
  terminalId, threadId, cwd: "/w", argv: ["sh"], title: `Shell ${terminalId}`, cols: 80, rows: 24, live: true,
});
const reqIdOf = (frame: ClientFrame | undefined) => (frame as { reqId: string }).reqId;
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

beforeEach(() => {
  useTerminalUiStateStore.setState({ terminalUiStateByThreadKey: {}, suppressedTerminalIdsByThreadKey: {} });
  useRightPanelStore.setState({ byThreadKey: {} });
});

it("a terminal tab whose terminal_close fails comes back with the error, after v1's exit fallback", async () => {
  const { client, sent, emit, removeHost } = host();
  const threadId = ThreadId.make("t-close-fails");
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, threadId);
  const registry = threadTerminals(client, threadId);
  const release = registry.acquire();
  try {
    emit({ type: "command_result", reqId: reqIdOf(sent.find((frame) => frame.type === "terminal_list")), ok: true,
      value: { terminals: [summary(threadId, "t1"), summary(threadId, "t2")] } } as HostFrame);
    await settle();
    useRightPanelStore.getState().openTerminal(ref, "t2");
    const surface = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces[0]!;
    expect(surface).toMatchObject({ kind: "terminal", terminalIds: ["t2"] });

    terminalSurfaceCloses(ref, registry).closeSurface(surface);
    await settle();
    // The tab left the store before the host answered (v1 finishClose).
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces).toEqual([]);
    const close = sent.find((frame) => frame.type === "terminal_close")!;
    expect(close).toMatchObject({ terminalId: "t2" });
    emit({ type: "command_result", reqId: reqIdOf(close), ok: false, error: { code: "internal", message: "close refused" } } as HostFrame);
    await settle();

    // v1 closeTerminalSession: a failed close types exit into the terminal.
    expect(sent.filter((frame) => frame.type === "terminal_input")).toMatchObject([{ terminalId: "t2", data: "exit\n" }]);
    // The terminal is shown again in an open, active terminal tab, and that tab's place carries the failure.
    const after = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
    expect(after.isOpen).toBe(true);
    expect(after.surfaces).toMatchObject([{ kind: "terminal", terminalIds: ["t2"], activeTerminalId: "t2" }]);
    expect(after.activeSurfaceId).toBe(after.surfaces[0]!.id);
    expect(registry.getState().errors.panel).toContain("close refused");
    expect(registry.getState().summaries?.map(({ terminalId }) => terminalId)).toEqual(["t1", "t2"]);
  } finally {
    release();
    removeHost();
  }
});
it("closeListed defers onConfirmed until live-PTY confirmation succeeds and runs synchronously when no prompt is needed", async () => {
  vi.stubGlobal("window", globalThis);
  const confirm = vi.spyOn(ensureLocalApi().dialogs, "confirm").mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  const { client, sent, emit, removeHost } = host();
  const threadId = ThreadId.make("t-close-listed");
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, threadId);
  const registry = threadTerminals(client, threadId);
  const release = registry.acquire();
  try {
    emit({ type: "command_result", reqId: reqIdOf(sent.find((frame) => frame.type === "terminal_list")), ok: true,
      value: { terminals: [summary(threadId, "t1"), summary(threadId, "t2")] } } as HostFrame);
    await settle();
    useRightPanelStore.getState().openTerminal(ref, "t1");
    useRightPanelStore.getState().openTerminal(ref, "t2");
    useRightPanelStore.getState().openSideChat(ref, { threadId: "side-1", title: "Side 1" });
    const terminalTabs = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.filter((s) => s.kind === "terminal");
    const onConfirmed = vi.fn();

    terminalSurfaceCloses(ref, registry).closeListed(terminalTabs, onConfirmed);
    await settle();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(onConfirmed).not.toHaveBeenCalled();
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces).toHaveLength(3);
    expect(sent.filter((frame) => frame.type === "terminal_close")).toEqual([]);

    terminalSurfaceCloses(ref, registry).closeListed(terminalTabs, onConfirmed);
    await settle();
    expect(onConfirmed).toHaveBeenCalledTimes(1);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.map(({ id }) => id)).toEqual(["side-chat:side-1"]);
    expect(sent.filter((f) => f.type === "terminal_close").map((f) => (f as { terminalId: string }).terminalId).toSorted()).toEqual(["t1", "t2"]);

    useRightPanelStore.getState().open(ref, "files");
    const filesTab = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.find((s) => s.kind === "files")!;
    const onSync = vi.fn();
    terminalSurfaceCloses(ref, registry).closeListed([filesTab], onSync);
    expect(onSync).toHaveBeenCalledTimes(1);
    expect(confirm).toHaveBeenCalledTimes(2);
  } finally {
    release();
    removeHost();
  }
});

it("batch closes confirm live PTYs, skip exited terminals, release mid-dialog splits, and protect new or reordered unconfirmed tabs", async () => {
  vi.stubGlobal("window", globalThis);
  const confirm = vi.spyOn(ensureLocalApi().dialogs, "confirm").mockResolvedValue(false);
  const openBatch = async (id: string, terminals: TerminalSummary[], openIds: string[]) => {
    const ctx = host();
    const threadId = ThreadId.make(id);
    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, threadId);
    const registry = threadTerminals(ctx.client, threadId);
    const release = registry.acquire();
    ctx.emit({ type: "command_result", reqId: reqIdOf(ctx.sent.find((f) => f.type === "terminal_list")), ok: true, value: { terminals } } as HostFrame);
    await settle();
    for (const tid of openIds) useRightPanelStore.getState().openTerminal(ref, tid);
    return { ...ctx, ref, registry, cleanup: () => { release(); ctx.removeHost(); } };
  };
  const closedIds = (sent: ClientFrame[]) => sent.filter((f) => f.type === "terminal_close").map((f) => (f as { terminalId: string }).terminalId).toSorted();

  const live = await openBatch("t-batch-confirm", [summary("t-batch-confirm", "t1"), summary("t-batch-confirm", "t2"), summary("t-batch-confirm", "t3")], ["t1", "t2", "t3"]);
  try {
    const surfaces = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, live.ref).surfaces;
    const closes = terminalSurfaceCloses(live.ref, live.registry);
    closes.closeOtherSurfaces(surfaces[0]!);
    closes.closeSurfacesToRight(surfaces[0]!);
    closes.closeAllSurfaces();
    await settle();
    expect(confirm).toHaveBeenCalledTimes(3);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, live.ref).surfaces).toHaveLength(3);
    expect(closedIds(live.sent)).toEqual([]);
    confirm.mockResolvedValueOnce(true);
    closes.closeAllSurfaces();
    await settle();
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, live.ref).surfaces).toHaveLength(0);
    expect(closedIds(live.sent)).toEqual(["t1", "t2", "t3"]);
  } finally { live.cleanup(); }

  confirm.mockClear();
  const exited = await openBatch("t-batch-exited", [{ ...summary("t-batch-exited", "t1"), live: false }, { ...summary("t-batch-exited", "t2"), live: false }], ["t1", "t2"]);
  try {
    terminalSurfaceCloses(exited.ref, exited.registry).closeAllSurfaces();
    await settle();
    expect(confirm).not.toHaveBeenCalled();
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, exited.ref).surfaces).toHaveLength(0);
  } finally { exited.cleanup(); }

  let resolveConfirm!: (value: boolean) => void;
  confirm.mockImplementationOnce(() => new Promise<boolean>((resolve) => { resolveConfirm = resolve; }));
  const race = await openBatch("t-batch-race", [summary("t-batch-race", "t1"), summary("t-batch-race", "t2"), summary("t-batch-race", "t3"), summary("t-batch-race", "t4")], ["t1", "t2", "t3"]);
  try {
    const t2Surface = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, race.ref).surfaces[1]!;
    terminalSurfaceCloses(race.ref, race.registry).closeSurfacesToRight(t2Surface);
    useRightPanelStore.getState().splitTerminal(race.ref, "terminal:t3", "t4");
    useRightPanelStore.getState().moveSurface(race.ref, "terminal:t1", 2);
    resolveConfirm(true);
    await settle();
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, race.ref).surfaces.map((s) => s.id)).toEqual(["terminal:t2", "terminal:t1"]);
    expect(closedIds(race.sent)).toEqual(["t3", "t4"]);
  } finally { race.cleanup(); }

  confirm.mockImplementationOnce(() => new Promise<boolean>((resolve) => { resolveConfirm = resolve; }));
  const openedRace = await openBatch("t-batch-open-race", [summary("t-batch-open-race", "t1"), summary("t-batch-open-race", "t2")], ["t1"]);
  try {
    terminalSurfaceCloses(openedRace.ref, openedRace.registry).closeAllSurfaces();
    useRightPanelStore.getState().openTerminal(openedRace.ref, "t2");
    resolveConfirm(true);
    await settle();
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, openedRace.ref).surfaces).toMatchObject([{ kind: "terminal", terminalIds: ["t2"] }]);
    expect(closedIds(openedRace.sent)).toEqual(["t1"]);
  } finally { openedRace.cleanup(); }
});
