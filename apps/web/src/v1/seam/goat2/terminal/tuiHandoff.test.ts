import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { describe, expect, it } from "vitest";
import { setWebLocaleForTest } from "../../../../i18n";
import { HostClient } from "../../../../host/client.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame, TerminalSummary } from "../../../../host/wire.ts";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { installTerminalHost } from "../../state/terminal";
import { threadTerminals } from "../../state/threadTerminals";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { runProjectScriptInDrawer } from "./projectScriptRun";
import { TUI_BUSY, TUI_NO_SESSION, TUI_OFFLINE, TUI_UNSUPPORTED, openThreadTuiInDrawer, tuiHandoffBlocker } from "./tuiHandoff";

// P3-T TUI hand-off: when the entry is offered, one terminal_open_tui per click placed as a new drawer terminal, and the
// host's refusal reported.

function host(state: ConnectionState = "open") {
  const sent: ClientFrame[] = [];
  const receivers = new Set<(frame: HostFrame) => void>();
  const transport: Transport = {
    state,
    send: (frame) => { sent.push(frame); },
    onFrame(receive) { receivers.add(receive); return () => { receivers.delete(receive); }; },
    onState: () => () => {},
    close: () => {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const emit = (frame: HostFrame) => { for (const receive of receivers) receive(frame); };
  const remove = installTerminalHost(client);
  const reply = (type: ClientFrame["type"], answer: Record<string, unknown>) => {
    const frame = (sent.filter((entry) => entry.type === type) as Array<{ reqId: string }>).at(-1);
    if (!frame) throw new Error(`no ${type} sent`);
    emit({ type: "command_result", reqId: frame.reqId, ...answer } as HostFrame);
  };
  return { client, sent, reply, remove };
}

const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const tui = (threadId: string, terminalId: string): TerminalSummary =>
  ({ terminalId, threadId, cwd: "/w/web", argv: ["codex", "resume", "019d"], title: "codex", cols: 120, rows: 30, live: true });
const layoutOf = (threadId: string) => selectThreadTerminalUiState(
  useTerminalUiStateStore.getState().terminalUiStateByThreadKey, scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)));

describe("tuiHandoffBlocker", () => {
  const codex = { driver: "codex" as const, id: "019d" };
  it("offers an idle (or failed) Codex or Claude thread with a native session", () => {
    expect(tuiHandoffBlocker({ status: "idle", engineRef: codex }, "open")).toBeNull();
    expect(tuiHandoffBlocker({ status: "failed", engineRef: { driver: "claudeAgent", id: "s" } }, "open")).toBeNull();
  });
  it("gives the host's reason otherwise, in the host's order", () => {
    for (const status of ["running", "queued", "needs_you"]) expect(tuiHandoffBlocker({ status, engineRef: null }, "open")).toBe(TUI_BUSY);
    expect(tuiHandoffBlocker({ status: "idle", engineRef: null }, "open")).toBe(TUI_NO_SESSION);
    expect(tuiHandoffBlocker({ status: "idle", engineRef: { driver: "grok", id: "g" } }, "open")).toBe(TUI_UNSUPPORTED);
    expect(tuiHandoffBlocker({ status: "idle", engineRef: { driver: { acpRegistry: { agentId: "kimi" } }, id: "k" } }, "open")).toBe(TUI_UNSUPPORTED);
    expect(tuiHandoffBlocker({ status: "idle", engineRef: codex }, "closed")).toBe(TUI_OFFLINE);
  });
});

describe("openThreadTuiInDrawer", () => {
  it("returns the localized remote terminal notice without opening a terminal", async () => {
    const machine = { name: " mac-studio ", nodeId: "remote-node" };
    const client = { getSnapshot: () => ({ state: { cards: { remote: { id: "remote", machine } } } }) } as unknown as HostClient;
    try {
      setWebLocaleForTest("en");
      expect(await openThreadTuiInDrawer(client, "remote")).toBe("Terminal on mac-studio is not available yet, Local threads only for now");
      setWebLocaleForTest("ko");
      expect(await openThreadTuiInDrawer(client, "remote")).toBe("mac-studio의 터미널은 아직 사용할 수 없습니다 · 현재는 로컬 스레드만 지원합니다");
    } finally {
      setWebLocaleForTest(null);
    }
  });
  it("sends one terminal_open_tui for two quick clicks and opens the drawer on the TUI terminal", async () => {
    const { client, sent, reply, remove } = host();
    const threadId = "t-tui";
    // The mounted drawer holds the thread's registry.
    const drawer = threadTerminals(client, threadId).acquire();
    try {
      const first = openThreadTuiInDrawer(client, threadId);
      const second = openThreadTuiInDrawer(client, threadId);
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      expect(sent.filter((frame) => frame.type === "terminal_open_tui")).toEqual([
        expect.objectContaining({ type: "terminal_open_tui", threadId, cols: 120, rows: 30 }),
      ]);
      expect(sent.some((frame) => frame.type === "terminal_open")).toBe(false);
      reply("terminal_open_tui", { ok: true, value: { threadId, terminal: tui(threadId, "t9") } });
      expect(await first).toBeNull();
      expect(await second).toBeNull();
      expect(layoutOf(threadId)).toMatchObject({ terminalOpen: true, activeTerminalId: "t9" });
      expect(threadTerminals(client, threadId).getState().summaries).toEqual([tui(threadId, "t9")]);
    } finally {
      drawer();
      remove();
    }
  });

  it("reads the TUI's grid when the frame is sent, after the list it waited for", async () => {
    const { client, sent, reply, remove } = host();
    const threadId = "t-tui-grid";
    const registry = threadTerminals(client, threadId);
    const drawer = registry.acquire();
    try {
      let grid = { cols: 25, rows: 10 };
      const run = registry.launchTui("drawer", () => {}, () => grid);
      await settle();
      expect(sent.some((frame) => frame.type === "terminal_open_tui")).toBe(false);
      // The drawer was laid out while the list was pending: the frame carries that grid.
      grid = { cols: 131, rows: 17 };
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      expect(sent.filter((frame) => frame.type === "terminal_open_tui")).toEqual([
        expect.objectContaining({ threadId, cols: 131, rows: 17 }),
      ]);
      reply("terminal_open_tui", { ok: true, value: { threadId, terminal: tui(threadId, "t3") } });
      expect(await run).toEqual(tui(threadId, "t3"));
    } finally {
      drawer();
      remove();
    }
  });

  it("reports the host's refusal as the drawer's error and places nothing", async () => {
    const { client, reply, remove } = host();
    const threadId = "t-tui-held";
    const held = "This session is open in the terminal. Close it or send from there.";
    const drawer = threadTerminals(client, threadId).acquire();
    try {
      const run = openThreadTuiInDrawer(client, threadId);
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      reply("terminal_open_tui", { ok: false, error: { code: "permission_denied", reason: "not_allowed", message: held, retryable: false } });
      expect(await run).toBe(held);
      expect(threadTerminals(client, threadId).getState().errors.drawer).toBe(held);
      expect(layoutOf(threadId).terminalIds).toEqual([]);
    } finally {
      drawer();
      remove();
    }
  });

  it("waits for the drawer's own pending open, then sends the TUI open", async () => {
    const { client, sent, reply, remove } = host();
    const threadId = "t-tui-busy";
    const registry = threadTerminals(client, threadId);
    const drawer = registry.acquire();
    try {
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      // The drawer opens its first shell; the click lands while that terminal_open is pending.
      const shell = registry.launch("/w/web", "drawer", () => {});
      const run = openThreadTuiInDrawer(client, threadId);
      await settle();
      expect(sent.some((frame) => frame.type === "terminal_open_tui")).toBe(false);
      reply("terminal_open", { ok: true, value: { threadId, terminal: { ...tui(threadId, "t1"), argv: ["/bin/zsh"], title: "zsh" } } });
      await shell;
      await settle();
      expect(sent.filter((frame) => frame.type === "terminal_open_tui")).toHaveLength(1);
      reply("terminal_open_tui", { ok: true, value: { threadId, terminal: tui(threadId, "t2") } });
      expect(await run).toBeNull();
      expect(layoutOf(threadId)).toMatchObject({ terminalOpen: true, activeTerminalId: "t2" });
    } finally {
      drawer();
      remove();
    }
  });

  it("sends both a queued project script open and the TUI open, one at a time, when both wait for the list", async () => {
    const { client, sent, reply, remove } = host();
    const threadId = "t-tui-queued";
    const registry = threadTerminals(client, threadId);
    const drawer = registry.acquire();
    try {
      // A project script run and the click both wait for the list: one of them takes the registry first, the other waits.
      const script = runProjectScriptInDrawer({ client, threadId, cwd: "/w/web", script: { name: "Dev", command: "pnpm dev" } });
      const run = openThreadTuiInDrawer(client, threadId);
      const opens = () => sent.filter((frame) => frame.type === "terminal_open" || frame.type === "terminal_open_tui").map(({ type }) => type);
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      expect(opens()).toEqual(["terminal_open_tui"]);
      reply("terminal_open_tui", { ok: true, value: { threadId, terminal: tui(threadId, "t1") } });
      expect(await run).toBeNull();
      await settle();
      expect(opens()).toEqual(["terminal_open_tui", "terminal_open"]);
      reply("terminal_open", { ok: true, value: { threadId, terminal: { ...tui(threadId, "t2"), argv: ["/bin/zsh"], title: "zsh" } } });
      expect(await script).toBeNull();
      expect(sent).toContainEqual(expect.objectContaining({ type: "terminal_input", terminalId: "t2" }));
      expect(layoutOf(threadId).terminalIds).toEqual(expect.arrayContaining(["t1", "t2"]));
    } finally {
      drawer();
      remove();
    }
  });

  it("shows a failure that has no host refusal (not connected) on the drawer's error line", async () => {
    const { client, sent, remove } = host("closed");
    const threadId = "t-tui-offline";
    const drawer = threadTerminals(client, threadId).acquire();
    try {
      expect(await openThreadTuiInDrawer(client, threadId)).toBe(TUI_OFFLINE);
      expect(threadTerminals(client, threadId).getState().errors.drawer).toBe(TUI_OFFLINE);
      expect(sent.some((frame) => frame.type === "terminal_open_tui")).toBe(false);
    } finally {
      drawer();
      remove();
    }
  });
});
