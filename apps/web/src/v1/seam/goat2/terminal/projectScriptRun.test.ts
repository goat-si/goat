import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { ProjectScript } from "@goat/contracts";
import { compileResolvedKeybindingRule } from "@goat/shared/keybindings";
import type { Project } from "@goat2/contracts-rs";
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
import { CANNOT_CHANGE_PROJECT_ACTIONS, projectScriptForShortcut, runProjectScriptInDrawer, scriptRunCwd, threadProjectScriptsOf } from "./projectScriptRun";

// P3-T project scripts, run side: the thread's project lookup, one new drawer terminal per run with v1's typed input,
// the failures a run reports, and script.<id>.run shortcuts.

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
  const reply = (type: ClientFrame["type"], answer: Record<string, unknown>, nth?: number) => {
    const frames = sent.filter((entry) => entry.type === type) as Array<{ reqId: string }>;
    const frame = nth === undefined ? frames.at(-1) : frames[nth];
    if (!frame) throw new Error(`no ${type} sent`);
    emit({ type: "command_result", reqId: frame.reqId, ...answer } as HostFrame);
  };
  return { client, sent, reply, remove };
}

/** Lets the run's awaited steps (list -> open -> input) go on; each step waits on one answered frame. */
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const summary = (threadId: string, terminalId: string, cwd: string): TerminalSummary =>
  ({ terminalId, threadId, cwd, argv: ["zsh"], title: "zsh", cols: 120, rows: 30, live: true });
const project = (id: string, scripts: Project["scripts"], o: Partial<Project> = {}): Project => ({
  id, title: id, workspaceRoot: `/w/${id}`, defaultModelSelection: null, scripts,
  createdAt: "2026-11-28T00:00:00.000Z", updatedAt: "2026-11-28T00:00:00.000Z", deletedAt: null, ...o,
});
const dev = { id: "dev", name: "Dev server", command: "pnpm dev", icon: "play", runOnWorktreeCreate: false } as const;

describe("threadProjectScriptsOf", () => {
  it("finds the thread's project by the card's projectId and reads its scripts", () => {
    const feed = { projects: [project("web", [dev]), project("api", [])], unavailable: null };
    expect(threadProjectScriptsOf("web", feed)).toMatchObject({ inProject: true, project: { id: "web" }, scripts: [dev] });
    expect(threadProjectScriptsOf("api", feed)).toMatchObject({ inProject: true, project: { id: "api" }, scripts: [] });
    expect(threadProjectScriptsOf(null, feed)).toMatchObject({ inProject: false, project: null, scripts: [] });
  });

  it("has no project for one the host does not list or archived, and carries the host's refusal", () => {
    const archived = { projects: [project("web", [dev], { archivedAt: "2026-11-28T01:00:00.000Z" })], unavailable: null };
    expect(threadProjectScriptsOf("web", archived)).toMatchObject({ inProject: true, project: null, scripts: [] });
    const refused = { projects: [], unavailable: "this feed is not available yet" };
    expect(threadProjectScriptsOf("web", refused)).toMatchObject({ inProject: true, project: null, unavailable: "this feed is not available yet" });
    expect(CANNOT_CHANGE_PROJECT_ACTIONS).toBe("This connection cannot change project actions.");
  });
});

describe("runProjectScriptInDrawer", () => {
  it("returns the localized remote terminal notice without opening a terminal", async () => {
    const machine = { name: " ", nodeId: "remote-node" };
    const client = { getSnapshot: () => ({ state: { cards: { remote: { id: "remote", machine } } } }) } as unknown as HostClient;
    try {
      setWebLocaleForTest("en");
      expect(await runProjectScriptInDrawer({ client, threadId: "remote", cwd: "/w/web", script: dev })).toBe("Terminal on remote-node is not available yet, Local threads only for now");
      setWebLocaleForTest("ko");
      expect(await runProjectScriptInDrawer({ client, threadId: "remote", cwd: "/w/web", script: dev })).toBe("remote-node의 터미널은 아직 사용할 수 없습니다 · 현재는 로컬 스레드만 지원합니다");
    } finally {
      setWebLocaleForTest(null);
    }
  });
  it("opens one new drawer terminal in the thread's folder at v1's script grid and types the command with v1's leading space", async () => {
    const { client, sent, reply, remove } = host();
    const threadId = "t-run";
    const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
    try {
      const run = runProjectScriptInDrawer({ client, threadId, cwd: "/w/web", script: dev });
      reply("terminal_list", { ok: true, value: { terminals: [summary(threadId, "old", "/w/web")] } });
      await settle();
      expect(sent.filter((frame) => frame.type === "terminal_open")).toEqual([
        expect.objectContaining({ threadId, cwd: "/w/web", cols: 120, rows: 30 }),
      ]);
      reply("terminal_open", { ok: true, value: { terminal: summary(threadId, "new", "/w/web") } });
      expect(await run).toBeNull();
      expect(sent.filter((frame) => frame.type === "terminal_input")).toEqual([{ type: "terminal_input", terminalId: "new", data: " pnpm dev\r" }]);
      // A new drawer tab, active, and the drawer open: the idle "old" shell is never reused (v1 canReuseTerminal false).
      const layout = selectThreadTerminalUiState(useTerminalUiStateStore.getState().terminalUiStateByThreadKey, threadRef);
      expect(layout).toMatchObject({ terminalOpen: true, activeTerminalId: "new" });
      expect(layout.terminalGroups.find((group) => group.terminalIds.includes("new"))?.terminalIds).toEqual(["new"]);
    } finally {
      remove();
    }
  });

  it("reports the host's refusal of terminal_open and types nothing", async () => {
    const { client, sent, reply, remove } = host();
    try {
      const run = runProjectScriptInDrawer({ client, threadId: "t-refused", cwd: "/gone", script: dev });
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      reply("terminal_open", { ok: false, error: { code: "terminal_error", message: "Terminal folder does not exist: /gone." } });
      expect(await run).toBe("Terminal folder does not exist: /gone.");
      expect(sent.some((frame) => frame.type === "terminal_input")).toBe(false);
    } finally {
      remove();
    }
  });

  it("reports a failed run without waiting when the host is not connected", async () => {
    const { client, sent, remove } = host("closed");
    try {
      expect(await runProjectScriptInDrawer({ client, threadId: "t-offline", cwd: "/w/web", script: dev }))
        .toBe('Failed to run script "Dev server".');
      expect(sent.some((frame) => frame.type === "terminal_open")).toBe(false);
    } finally {
      remove();
    }
  });

  it("a run started before the previous run's terminal opened waits for it, so both runs get a terminal", async () => {
    const { client, sent, reply, remove } = host();
    const threadId = "t-two-runs";
    const opens = () => sent.filter((frame) => frame.type === "terminal_open");
    try {
      const first = runProjectScriptInDrawer({ client, threadId, cwd: "/w/web", script: dev });
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      expect(opens()).toHaveLength(1);
      // B starts while A's terminal_open is unanswered: it waits (v1 opens a terminal per run), it does not fail.
      const second = runProjectScriptInDrawer({ client, threadId, cwd: "/w/web", script: { name: "Test", command: "pnpm test" } });
      await settle();
      expect(opens()).toHaveLength(1);
      reply("terminal_open", { ok: true, value: { terminal: summary(threadId, "a", "/w/web") } }, 0);
      expect(await first).toBeNull();
      await settle();
      expect(opens()).toHaveLength(2);
      reply("terminal_open", { ok: true, value: { terminal: summary(threadId, "b", "/w/web") } }, 1);
      expect(await second).toBeNull();
      expect(sent.filter((frame) => frame.type === "terminal_input")).toEqual([
        { type: "terminal_input", terminalId: "a", data: " pnpm dev\r" },
        { type: "terminal_input", terminalId: "b", data: " pnpm test\r" },
      ]);
    } finally {
      remove();
    }
  });

  it("three quick runs before the first terminal_open is answered each open their own terminal and type into it", async () => {
    const { client, sent, reply, remove } = host();
    const threadId = "t-three-runs";
    const opens = () => sent.filter((frame) => frame.type === "terminal_open");
    const scripts = [dev, { name: "Test", command: "pnpm test" }, { name: "Lint", command: "pnpm lint" }];
    try {
      const a = runProjectScriptInDrawer({ client, threadId, cwd: "/w/web", script: scripts[0]! });
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      // B and C start while A's terminal_open is unanswered. Without the per-thread queue both wake when A's open is
      // answered and the second of them finds B's open in flight, so it fails instead of opening its own terminal.
      const b = runProjectScriptInDrawer({ client, threadId, cwd: "/w/web", script: scripts[1]! });
      const c = runProjectScriptInDrawer({ client, threadId, cwd: "/w/web", script: scripts[2]! });
      await settle();
      expect(opens()).toHaveLength(1);
      for (const [nth, id] of ["a", "b", "c"].entries()) {
        await settle();
        expect(opens()).toHaveLength(nth + 1);
        reply("terminal_open", { ok: true, value: { terminal: summary(threadId, id, "/w/web") } }, nth);
      }
      expect(await Promise.all([a, b, c])).toEqual([null, null, null]);
      expect(opens()).toHaveLength(3);
      expect(sent.filter((frame) => frame.type === "terminal_input")).toEqual([
        { type: "terminal_input", terminalId: "a", data: " pnpm dev\r" },
        { type: "terminal_input", terminalId: "b", data: " pnpm test\r" },
        { type: "terminal_input", terminalId: "c", data: " pnpm lint\r" },
      ]);
    } finally {
      remove();
    }
  });

  it("a run waits for a drawer terminal_open that is still in flight, then opens its own", async () => {
    const { client, sent, reply, remove } = host();
    const threadId = "t-plus";
    const registry = threadTerminals(client, threadId);
    const release = registry.acquire();
    try {
      reply("terminal_list", { ok: true, value: { terminals: [] } });
      await settle();
      // The drawer's "+" opens a terminal; the script run starts before the host answers it.
      const plus = registry.launch("/w/web", "drawer", () => {});
      const run = runProjectScriptInDrawer({ client, threadId, cwd: "/w/web", script: dev });
      await settle();
      expect(sent.filter((frame) => frame.type === "terminal_open")).toHaveLength(1);
      reply("terminal_open", { ok: true, value: { terminal: summary(threadId, "plus", "/w/web") } }, 0);
      expect(await plus).toMatchObject({ terminalId: "plus" });
      await settle();
      reply("terminal_open", { ok: true, value: { terminal: summary(threadId, "script", "/w/web") } }, 1);
      expect(await run).toBeNull();
      expect(sent.filter((frame) => frame.type === "terminal_input")).toEqual([{ type: "terminal_input", terminalId: "script", data: " pnpm dev\r" }]);
    } finally {
      release();
      remove();
    }
  });
});

describe("scriptRunCwd", () => {
  it("runs in the thread's folder, or the project's root for a thread without one (v1 targetCwd)", () => {
    expect(scriptRunCwd("/w/web/.worktrees/a", { workspaceRoot: "/w/web" })).toBe("/w/web/.worktrees/a");
    expect(scriptRunCwd("", { workspaceRoot: "/w/web" })).toBe("/w/web");
    expect(scriptRunCwd(null, { workspaceRoot: "/w/web" })).toBe("/w/web");
  });
});

describe("projectScriptForShortcut", () => {
  const scripts: ProjectScript[] = [dev, { ...dev, id: "test", name: "Test", command: "pnpm test", icon: "test" }];
  const bound = [compileResolvedKeybindingRule({ key: "mod+shift+y", command: "script.test.run" })!];
  const key = (o: Partial<KeyboardEvent>) => ({ key: "y", code: "KeyY", metaKey: true, shiftKey: true, ctrlKey: false, altKey: false, ...o }) as KeyboardEvent;

  it("runs the script whose script.<id>.run binding matches (v1 ChatView fallback)", () => {
    expect(projectScriptForShortcut(key({}), scripts, bound, { terminalFocus: false, terminalOpen: false }, "MacIntel")?.id).toBe("test");
  });

  it("runs nothing for another chord, a script the project lacks, or v1's defaults (no script bindings)", () => {
    expect(projectScriptForShortcut(key({ shiftKey: false }), scripts, bound, { terminalFocus: false, terminalOpen: false }, "MacIntel")).toBeNull();
    expect(projectScriptForShortcut(key({}), [dev], bound, { terminalFocus: false, terminalOpen: false }, "MacIntel")).toBeNull();
    expect(projectScriptForShortcut(key({}), scripts, [], { terminalFocus: false, terminalOpen: false }, "MacIntel")).toBeNull();
  });

  it("leaves a chord v1 binds by default to its own command (v1 resolveChatShortcutCommand: primary first)", () => {
    const onReopen = [compileResolvedKeybindingRule({ key: "mod+shift+t", command: "script.test.run" })!];
    const reopen = key({ key: "t", code: "KeyT" });
    expect(projectScriptForShortcut(reopen, scripts, onReopen, { terminalFocus: false, terminalOpen: false }, "MacIntel")).toBeNull();
  });
});
