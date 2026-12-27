// Pure command builders, pending-answer lifecycle and answer shaping behind HostClient's settings layer: MCP and skill
// edits, forwarded reads (skills, desktop apps, appearance, client settings), fleet updates, SSH, tailnet, code join
// and machine identity. Web (apps/web/src/host/client/settings.ts) plugs its socket and request maps in through the
// ports below; the phone runtime can use the same builders. No DOM, React, Electron or React Native.
import type { ClientFrame, CommandError, MachineRef, ThreadId } from "@goat2/contracts-rs";
import { failedCommandResult, noAnswerResult, notConnectedResult, parseErrorAnswer, refusedAnswer, type RefusedAnswer } from "./commandAnswer.ts";
import type { TimerPort } from "./ports.ts";
import type { CommandResult, FrameOf } from "./wire.ts";

type BodyOf<T extends ClientFrame["type"]> = Omit<FrameOf<ClientFrame, T>, "reqId" | "clientRequestId">;

/** The socket side of a request the platform answers by reqId (its pending map is the one the frame handler settles). */
export interface PendingAnswerPort {
  readonly isOpen: () => boolean;
  readonly newId: () => string;
  readonly send: (frame: ClientFrame) => void;
  readonly pending: Map<string, (result: CommandResult) => void>;
  readonly timers: TimerPort;
}
export interface PendingAnswerRequest {
  readonly frame: (reqId: string) => ClientFrame;
  readonly timeoutMs: number;
  /** The error while the socket is closed (default: notConnectedResult's). */
  readonly closedError?: CommandError;
  /** The error when the host is silent past timeoutMs (default: noAnswerResult's). */
  readonly timeoutError?: CommandError;
  /** Where the platform remembers the request so an anonymous refusal can be tied back to it. */
  readonly track?: { readonly add: (reqId: string) => unknown; readonly delete: (reqId: string) => unknown };
}


/** Sends one frame and resolves with the host's command_result for its reqId, the closed error while disconnected, or
 * the timeout error. A request someone else settled (a disconnect, an anonymous refusal) is not answered again. */
export function awaitHostAnswer(port: PendingAnswerPort, request: PendingAnswerRequest): Promise<CommandResult> {
  const reqId = port.newId();
  if (!port.isOpen()) return Promise.resolve(request.closedError ? failedCommandResult(reqId, { ...request.closedError }) : notConnectedResult(reqId));
  return new Promise((resolve) => {
    const timer = port.timers.setTimeout(() => {
      request.track?.delete(reqId);
      if (!port.pending.delete(reqId)) return;
      resolve(request.timeoutError ? failedCommandResult(reqId, { ...request.timeoutError }) : noAnswerResult(reqId));
    }, request.timeoutMs);
    request.track?.add(reqId);
    port.pending.set(reqId, (result) => {
      port.timers.clearTimeout(timer);
      request.track?.delete(reqId);
      resolve(result);
    });
    port.send(request.frame(reqId));
  });
}

/** A per-command timeout, unless the client's command timeout was changed from its default (tests set it). */
export function commandTimeoutFor(currentMs: number, defaultMs: number, commandMs: number): number {
  return currentMs === defaultMs ? commandMs : currentMs;
}

/** How long the long fleet commands may take on the host. */
export const FLEET_COMMAND_TIMEOUT_MS = {
  fleet_update_check: 30_000,
  fleet_update_apply: 120_000,
  // The host may wait up to 5.5 minutes on one OpenCodex Child (P1-03.1): wait longer than it.
  opencodex_sync: 480_000,
  ssh_host_prepare: 120_000,
} as const;
export type FleetCommandType = keyof typeof FLEET_COMMAND_TIMEOUT_MS;

/** A server may take 4 seconds to end and 10 to listen again, and others may be stopped before it. */
export const PROJECT_SERVER_COMMAND_TIMEOUT_MS = 40_000;

/** How long the Add a machine and identity commands may take on the host. */
export const MACHINE_COMMAND_TIMEOUT_MS = {
  /** Checks, installs GOAT and joins the machine. */
  ssh_connect: 6 * 60_000,
  /** Reads the other machine's key, dials it and runs the handshake before it answers. */
  code_join_start: 60_000,
  /** Waits up to 10 minutes for the other machine's person. */
  code_join_finish: 12 * 60_000,
  /** Mints a single-use Pen 2 invite token via Pen control socket. */
  machine_invite_create: 20_000,
  /** Joins another machine's Pen 2 fleet over relay using a single-use invite token. */
  machine_join_invite: 60_000,
  /** Two Pen writes (up to 30 s each on the host) and a read. */
  identity_set: 90_000,
} as const;

export type ForwardReadType =
  | "rescan_global_skills"
  | "list_desktop_apps"
  | "read_appearance"
  | "update_appearance"
  | "client_settings_get"
  | "client_settings_update";
/** Which request map a forwarded read is tracked in, so an older host's anonymous refusal answers the right one. */
export function forwardReadKind(type: ForwardReadType): "client_settings" | "appearance" | "forward_read" {
  if (type === "client_settings_get" || type === "client_settings_update") return "client_settings";
  if (type === "read_appearance" || type === "update_appearance") return "appearance";
  return "forward_read";
}

export type HostAnswer<T> = { readonly ok: true; readonly value: T } | RefusedAnswer;

/** A command's answer through parse; a value parse rejects is an internal parse_error naming the command. */
export function parsedAnswer<T>(result: CommandResult, parse: (value: unknown) => T | null | undefined, commandType: string): HostAnswer<T> {
  if (!result.ok) return refusedAnswer(result.error);
  const value = parse(result.value);
  return value === null || value === undefined ? parseErrorAnswer(commandType) : { ok: true, value };
}

/** patch_mcp_server: only the fields given (an empty removeKeys is left out). */
export function patchMcpServerBody(
  name: string,
  patch: { readonly enabled?: boolean; readonly removeKeys?: ReadonlyArray<string> },
  machine?: MachineRef,
): BodyOf<"patch_mcp_server"> {
  return {
    type: "patch_mcp_server",
    name,
    ...(patch.enabled !== undefined ? { enabled: patch.enabled } : {}),
    ...(patch.removeKeys && patch.removeKeys.length > 0 ? { removeKeys: [...patch.removeKeys] } : {}),
    ...(machine ? { machine } : {}),
  };
}

export interface RescanGlobalSkillsOptions {
  readonly threadId?: ThreadId;
  readonly cwd?: string;
  readonly includeBuiltIn?: boolean;
  /** Another machine's own global skills (Settings > Skills & MCP; host_status remoteSkillsMcp). */
  readonly machine?: MachineRef;
}
export function rescanGlobalSkillsBody(options: RescanGlobalSkillsOptions): BodyOf<"rescan_global_skills"> {
  return {
    type: "rescan_global_skills",
    ...(options.threadId !== undefined ? { threadId: options.threadId } : {}),
    ...(options.cwd !== undefined ? { cwd: options.cwd } : {}),
    ...(options.includeBuiltIn !== undefined ? { includeBuiltIn: options.includeBuiltIn } : {}),
    ...(options.machine !== undefined ? { machine: options.machine } : {}),
  };
}
/** The composer skill catalog read: a thread on another machine reads that machine's skills (no cwd from here). */
export function composerSkillsBody(
  input: { readonly threadId?: string | null; readonly cwd?: string | null; readonly machine?: MachineRef | null },
  target: { readonly threadId: string; readonly machine?: MachineRef } | null,
): BodyOf<"rescan_global_skills"> {
  if (target?.machine) return { type: "rescan_global_skills", threadId: target.threadId, machine: target.machine, includeBuiltIn: true };
  if (input.machine) return { type: "rescan_global_skills", machine: input.machine, includeBuiltIn: true };
  return {
    type: "rescan_global_skills",
    ...(input.threadId ? { threadId: input.threadId } : {}),
    ...(input.cwd ? { cwd: input.cwd } : {}),
    includeBuiltIn: true,
  };
}

export function fleetUpdateCheckBody(input: { readonly force?: boolean; readonly hosts?: ReadonlyArray<string> }) {
  return {
    type: "fleet_update_check" as const,
    ...(input.force !== undefined ? { force: input.force } : {}),
    ...(input.hosts !== undefined ? { hosts: input.hosts } : {}),
  };
}
export function fleetUpdateApplyBody(input: { readonly serverIds: ReadonlyArray<string>; readonly runtimeIds: ReadonlyArray<string>; readonly force?: boolean }): BodyOf<"fleet_update_apply"> {
  return {
    type: "fleet_update_apply",
    serverIds: [...input.serverIds],
    runtimeIds: [...input.runtimeIds],
    ...(input.force === true ? { force: true } : {}),
  };
}
export function openCodexSyncBody(input: { readonly dryRun?: boolean; readonly hostIds?: ReadonlyArray<string> }) {
  return {
    type: "opencodex_sync" as const,
    ...(input.dryRun !== undefined ? { dryRun: input.dryRun } : {}),
    ...(input.hostIds !== undefined ? { hostIds: input.hostIds } : {}),
  };
}
export function sshHostPrepareBody(input: { readonly host: string; readonly hostId?: string }) {
  return { type: "ssh_host_prepare" as const, host: input.host, ...(input.hostId !== undefined ? { hostId: input.hostId } : {}) };
}
