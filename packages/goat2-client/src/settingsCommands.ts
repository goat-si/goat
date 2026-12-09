// Pure command builders, pending-answer lifecycle and answer shaping behind HostClient's settings layer: MCP and skill
// edits, forwarded reads (skills, desktop apps, appearance, client settings), fleet updates, SSH, tailnet, code join
// and machine identity. Web (apps/web/src/host/client/settings.ts) plugs its socket and request maps in through the
// ports below; the phone runtime can use the same builders. No DOM, React, Electron or React Native.
import type {
  ClientAppearanceSettings,
  ClientFrame,
  CommandError,
  EnvironmentThemeRecord,
  MachineColorRecord,
  MachineRef,
  ThreadId,
} from "@goat2/contracts-rs";
import type { TimerPort } from "./ports.ts";
import type { CommandResult, FrameOf } from "./wire.ts";

type BodyOf<T extends ClientFrame["type"]> = Omit<FrameOf<ClientFrame, T>, "reqId" | "clientRequestId">;

export const NOT_CONNECTED_ERROR: CommandError = {
  code: "unavailable",
  reason: "not_connected",
  message: "Not connected to the host.",
  retryable: true,
};
export const NO_ANSWER_ERROR: CommandError = {
  code: "unknown_outcome",
  reason: "no_answer",
  message: "No answer from the host yet.",
  retryable: false,
};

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
  /** The answer while the socket is closed (default NOT_CONNECTED_ERROR). */
  readonly closedError?: CommandError;
  /** The answer when the host is silent past timeoutMs (default NO_ANSWER_ERROR). */
  readonly timeoutError?: CommandError;
  /** Where the platform remembers the request so an anonymous refusal can be tied back to it. */
  readonly track?: { readonly add: (reqId: string) => unknown; readonly delete: (reqId: string) => unknown };
}

const failed = (reqId: string, error: CommandError): CommandResult => ({ type: "command_result", reqId, ok: false, error: { ...error } });

/** Sends one frame and resolves with the host's command_result for its reqId, the closed error while disconnected, or
 * the timeout error. A request someone else settled (a disconnect, an anonymous refusal) is not answered again. */
export function awaitHostAnswer(port: PendingAnswerPort, request: PendingAnswerRequest): Promise<CommandResult> {
  const reqId = port.newId();
  if (!port.isOpen()) return Promise.resolve(failed(reqId, request.closedError ?? NOT_CONNECTED_ERROR));
  return new Promise((resolve) => {
    const timer = port.timers.setTimeout(() => {
      request.track?.delete(reqId);
      if (!port.pending.delete(reqId)) return;
      resolve(failed(reqId, request.timeoutError ?? NO_ANSWER_ERROR));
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

/** How long the Add a machine and identity commands may take on the host. */
export const MACHINE_COMMAND_TIMEOUT_MS = {
  /** Checks, installs GOAT and joins the machine. */
  ssh_connect: 6 * 60_000,
  /** Reads the other machine's key, dials it and runs the handshake before it answers. */
  code_join_start: 60_000,
  /** Waits up to 10 minutes for the other machine's person. */
  code_join_finish: 12 * 60_000,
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

export type UnsupportedPredicate = (error: CommandError | undefined) => boolean;
export type RefusedAnswer = { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };
export type HostAnswer<T> = { readonly ok: true; readonly value: T } | RefusedAnswer;

/** A failed command as an answer: unsupported when the host does not know the command. */
export function refusedAnswer(error: CommandError | undefined, isUnsupported: UnsupportedPredicate): RefusedAnswer {
  return { ok: false, unsupported: isUnsupported(error), ...(error ? { error } : {}) };
}

/** A command's answer through parse; a value parse rejects is an internal parse_error naming the command. */
export function parsedAnswer<T>(
  result: CommandResult,
  parse: (value: unknown) => T | null | undefined,
  commandType: string,
  isUnsupported: UnsupportedPredicate,
): HostAnswer<T> {
  if (!result.ok) return refusedAnswer(result.error, isUnsupported);
  const value = parse(result.value);
  if (value === null || value === undefined) {
    return {
      ok: false,
      unsupported: false,
      error: { code: "internal", reason: "parse_error", message: "Host returned an unexpected " + commandType + " response.", retryable: false },
    };
  }
  return { ok: true, value };
}

export type CommandValueAnswer<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly message: string; readonly retryable: boolean };
/** The value a command answers under key (sshHosts, identity, ...), or the host's message (fallbackMessage without one). */
export function commandValue<T>(result: CommandResult, key: string, fallbackMessage: string): CommandValueAnswer<T> {
  const value = (result.value as Record<string, unknown> | undefined)?.[key] as T | undefined;
  if (!result.ok || value === undefined) {
    return { ok: false, message: result.error?.message ?? fallbackMessage, retryable: result.error?.retryable === true };
  }
  return { ok: true, value };
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);

/** read_appearance's answer (nested under appearance or bare), with defaults; null when it is not an object. */
export function parseAppearanceRead(value: unknown): ClientAppearanceSettings | null {
  const nested = value !== null && typeof value === "object" ? (value as Record<string, unknown>)["appearance"] : undefined;
  const raw = nested ?? value;
  if (!isObject(raw)) return null;
  const themeMode = typeof raw["themeMode"] === "string" ? raw["themeMode"] : "system";
  const themeId = typeof raw["themeId"] === "string" ? raw["themeId"] : typeof raw["activeThemeId"] === "string" ? raw["activeThemeId"] : undefined;
  const customThemes = Array.isArray(raw["customThemes"]) ? (raw["customThemes"] as EnvironmentThemeRecord[]) : [];
  const environmentTheme = raw["environmentTheme"] && typeof raw["environmentTheme"] === "object" ? (raw["environmentTheme"] as EnvironmentThemeRecord) : undefined;
  const machineColor = raw["machineColor"] && typeof raw["machineColor"] === "object" ? (raw["machineColor"] as MachineColorRecord) : undefined;
  return {
    themeMode,
    ...(themeId !== undefined ? { themeId } : {}),
    customThemes,
    ...(environmentTheme !== undefined ? { environmentTheme } : {}),
    ...(machineColor !== undefined ? { machineColor } : {}),
  };
}
/** The appearance update_appearance saved, when the host returned one. */
export function appearanceUpdateValue(value: unknown): ClientAppearanceSettings | undefined {
  const raw = isObject(value) ? value["appearance"] : undefined;
  return isObject(raw) ? (raw as ClientAppearanceSettings) : undefined;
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
  input: { readonly threadId?: string | null; readonly cwd?: string | null },
  target: { readonly threadId: string; readonly machine?: MachineRef } | null,
): BodyOf<"rescan_global_skills"> {
  if (target?.machine) return { type: "rescan_global_skills", threadId: target.threadId, machine: target.machine, includeBuiltIn: true };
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
export function fleetUpdateApplyBody(input: { readonly serverIds: ReadonlyArray<string>; readonly runtimeIds: ReadonlyArray<string> }): BodyOf<"fleet_update_apply"> {
  return { type: "fleet_update_apply", serverIds: [...input.serverIds], runtimeIds: [...input.runtimeIds] };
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
