import { describe, expect, it } from "vitest";
import type { ClientFrame, CommandError } from "@goat2/contracts-rs";
import {
  FLEET_COMMAND_TIMEOUT_MS,
  NO_ANSWER_ERROR,
  NOT_CONNECTED_ERROR,
  appearanceUpdateValue,
  awaitHostAnswer,
  commandTimeoutFor,
  commandValue,
  composerSkillsBody,
  fleetUpdateApplyBody,
  fleetUpdateCheckBody,
  forwardReadKind,
  openCodexSyncBody,
  parseAppearanceRead,
  parsedAnswer,
  patchMcpServerBody,
  refusedAnswer,
  rescanGlobalSkillsBody,
  sshHostPrepareBody,
  type PendingAnswerPort,
} from "./settingsCommands.ts";
import type { CommandResult } from "./wire.ts";

function fakeTimers() {
  const handles = new Map<number, () => void>();
  let next = 0;
  return {
    handles,
    port: {
      setTimeout: (cb: () => void) => { handles.set(++next, cb); return next; },
      clearTimeout: (h: unknown) => { handles.delete(h as number); },
    },
    fireAll: () => { for (const [h, cb] of [...handles]) { handles.delete(h); cb(); } },
  };
}

function fakePort(open = true) {
  const timers = fakeTimers();
  let id = 0;
  const port: PendingAnswerPort & { sent: ClientFrame[] } = {
    sent: [],
    isOpen: () => open,
    newId: () => "req-" + ++id,
    send: (frame) => { port.sent.push(frame); },
    pending: new Map(),
    timers: timers.port,
  };
  return { port, timers };
}

const ok = (reqId: string, value: unknown): CommandResult => ({ type: "command_result", reqId, ok: true, value } as unknown as CommandResult);
const failed = (error: CommandError): CommandResult => ({ type: "command_result", reqId: "r", ok: false, error });
const unknownCommand: CommandError = { code: "unavailable", reason: "unknown_command", message: "unknown command", retryable: false };
const isUnsupported = (error: CommandError | undefined) => error?.reason === "unknown_command";

describe("awaitHostAnswer", () => {
  it("answers not connected without sending while the socket is closed", async () => {
    const { port } = fakePort(false);
    const result = await awaitHostAnswer(port, { frame: (reqId) => ({ type: "identity_read", reqId } as unknown as ClientFrame), timeoutMs: 10 });
    expect(result).toEqual({ type: "command_result", reqId: "req-1", ok: false, error: NOT_CONNECTED_ERROR });
    expect(port.sent).toEqual([]);
  });

  it("sends the frame, tracks the request and resolves with the host's answer", async () => {
    const { port, timers } = fakePort();
    const tracked = new Set<string>();
    const answer = awaitHostAnswer(port, { frame: (reqId) => ({ type: "read_appearance", reqId } as unknown as ClientFrame), timeoutMs: 10, track: tracked });
    expect(port.sent).toEqual([{ type: "read_appearance", reqId: "req-1" }]);
    expect(tracked.has("req-1")).toBe(true);
    port.pending.get("req-1")!(ok("req-1", { a: 1 }));
    await expect(answer).resolves.toEqual(ok("req-1", { a: 1 }));
    expect(tracked.size).toBe(0);
    expect(timers.handles.size).toBe(0);
  });

  it("times out with the given error and forgets the request", async () => {
    const { port, timers } = fakePort();
    const tracked = new Set<string>();
    const timeoutError: CommandError = { code: "timeout", reason: "client_timeout", message: "slow", retryable: true };
    const answer = awaitHostAnswer(port, { frame: (reqId) => ({ type: "live_view_input", reqId } as unknown as ClientFrame), timeoutMs: 10, track: tracked, timeoutError });
    timers.fireAll();
    await expect(answer).resolves.toEqual({ type: "command_result", reqId: "req-1", ok: false, error: timeoutError });
    expect(port.pending.size).toBe(0);
    expect(tracked.size).toBe(0);
  });

  it("defaults the timeout error to no answer", async () => {
    const { port, timers } = fakePort();
    const answer = awaitHostAnswer(port, { frame: (reqId) => ({ type: "x", reqId } as unknown as ClientFrame), timeoutMs: 10 });
    timers.fireAll();
    await expect(answer).resolves.toMatchObject({ ok: false, error: NO_ANSWER_ERROR });
  });

  it("ignores its timer after someone else settled the request", async () => {
    const { port, timers } = fakePort();
    let settled = 0;
    void awaitHostAnswer(port, { frame: (reqId) => ({ type: "x", reqId } as unknown as ClientFrame), timeoutMs: 10 }).then(() => { settled++; });
    port.pending.delete("req-1");
    timers.fireAll();
    await Promise.resolve();
    expect(settled).toBe(0);
  });
});

describe("timeouts and routing", () => {
  it("uses the per-command timeout only while the client keeps the default", () => {
    expect(commandTimeoutFor(15_000, 15_000, FLEET_COMMAND_TIMEOUT_MS.opencodex_sync)).toBe(480_000);
    expect(commandTimeoutFor(50, 15_000, FLEET_COMMAND_TIMEOUT_MS.opencodex_sync)).toBe(50);
  });

  it("routes forwarded reads to the tracker the frame handler reads", () => {
    expect(forwardReadKind("client_settings_get")).toBe("client_settings");
    expect(forwardReadKind("client_settings_update")).toBe("client_settings");
    expect(forwardReadKind("read_appearance")).toBe("appearance");
    expect(forwardReadKind("update_appearance")).toBe("appearance");
    expect(forwardReadKind("rescan_global_skills")).toBe("forward_read");
    expect(forwardReadKind("list_desktop_apps")).toBe("forward_read");
  });
});

describe("answers", () => {
  it("marks a refusal unsupported only when the predicate says so", () => {
    expect(refusedAnswer(unknownCommand, isUnsupported)).toEqual({ ok: false, unsupported: true, error: unknownCommand });
    expect(refusedAnswer(undefined, isUnsupported)).toEqual({ ok: false, unsupported: false });
  });

  it("parses a successful answer and reports a parse error for an unexpected value", () => {
    const parse = (v: unknown) => (typeof v === "number" ? v : null);
    expect(parsedAnswer(ok("r", 3), parse, "fleet_update_check", isUnsupported)).toEqual({ ok: true, value: 3 });
    expect(parsedAnswer(ok("r", "x"), parse, "fleet_update_check", isUnsupported)).toEqual({
      ok: false,
      unsupported: false,
      error: { code: "internal", reason: "parse_error", message: "Host returned an unexpected fleet_update_check response.", retryable: false },
    });
    expect(parsedAnswer(failed(unknownCommand), parse, "fleet_update_check", isUnsupported)).toEqual({ ok: false, unsupported: true, error: unknownCommand });
  });

  it("extracts a keyed command value or the host's message", () => {
    expect(commandValue(ok("r", { identity: { ownerName: "A" } }), "identity", "fallback")).toEqual({ ok: true, value: { ownerName: "A" } });
    expect(commandValue(ok("r", {}), "identity", "fallback")).toEqual({ ok: false, message: "fallback", retryable: false });
    const retry: CommandError = { code: "unavailable", reason: "x", message: "later", retryable: true };
    expect(commandValue(failed(retry), "identity", "fallback")).toEqual({ ok: false, message: "later", retryable: true });
  });
});

describe("appearance", () => {
  it("reads nested or bare appearance with defaults and the legacy activeThemeId", () => {
    expect(parseAppearanceRead({ appearance: { themeMode: "dark", themeId: "t" } })).toEqual({ themeMode: "dark", themeId: "t", customThemes: [] });
    expect(parseAppearanceRead({ activeThemeId: "legacy", customThemes: [{ id: "c" }], machineColor: { hue: 1 } })).toEqual({
      themeMode: "system", themeId: "legacy", customThemes: [{ id: "c" }], machineColor: { hue: 1 },
    });
    expect(parseAppearanceRead({ appearance: null, themeMode: "dark" })).toEqual({ themeMode: "dark", customThemes: [] });
    expect(parseAppearanceRead([])).toBeNull();
    expect(parseAppearanceRead(undefined)).toBeNull();
  });

  it("returns the saved appearance only when it is an object", () => {
    expect(appearanceUpdateValue({ appearance: { themeMode: "light" } })).toEqual({ themeMode: "light" });
    expect(appearanceUpdateValue({ appearance: [] })).toBeUndefined();
    expect(appearanceUpdateValue(undefined)).toBeUndefined();
  });
});

describe("command bodies", () => {
  it("patches an MCP server with only the fields given", () => {
    expect(patchMcpServerBody("s", { removeKeys: [] })).toEqual({ type: "patch_mcp_server", name: "s" });
    expect(patchMcpServerBody("s", { enabled: false, removeKeys: ["K"] }, { nodeId: "n", name: "N" })).toEqual({
      type: "patch_mcp_server", name: "s", enabled: false, removeKeys: ["K"], machine: { nodeId: "n", name: "N" },
    });
  });

  it("builds rescan and composer skill reads for local and remote threads", () => {
    expect(rescanGlobalSkillsBody({ cwd: "/w", includeBuiltIn: true })).toEqual({ type: "rescan_global_skills", cwd: "/w", includeBuiltIn: true });
    expect(composerSkillsBody({ threadId: "t", cwd: "/w" }, null)).toEqual({ type: "rescan_global_skills", threadId: "t", cwd: "/w", includeBuiltIn: true });
    const machine = { nodeId: "n", name: "N" };
    expect(composerSkillsBody({ threadId: "k", cwd: "/w" }, { threadId: "raw", machine })).toEqual({ type: "rescan_global_skills", threadId: "raw", machine, includeBuiltIn: true });
  });

  it("builds fleet update bodies without undefined fields", () => {
    expect(fleetUpdateCheckBody({})).toEqual({ type: "fleet_update_check" });
    expect(fleetUpdateCheckBody({ force: true, hosts: ["a"] } as never)).toEqual({ type: "fleet_update_check", force: true, hosts: ["a"] });
    const serverIds = ["s"];
    const apply = fleetUpdateApplyBody({ serverIds, runtimeIds: [] });
    expect(apply).toEqual({ type: "fleet_update_apply", serverIds: ["s"], runtimeIds: [] });
    expect(apply.serverIds).not.toBe(serverIds);
    expect(openCodexSyncBody({ dryRun: true })).toEqual({ type: "opencodex_sync", dryRun: true });
    expect(sshHostPrepareBody({ host: "h" })).toEqual({ type: "ssh_host_prepare", host: "h" });
  });
});
