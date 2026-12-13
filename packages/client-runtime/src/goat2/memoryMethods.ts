// The session's memory commands and feed; the method names and the status decode are @goat2/client/memory.
import type { CommandValue, HostSettings, MemoryEpisodicRetention, ServerProviderEntry } from "@goat2/contracts-rs";
import { driverDisplayLabel } from "@goat2/usage-model/drivers";
import { GOAT2_MEMORY_METHODS, GOAT2_SESSION_METHODS, decodeGoat2MemoryStatus } from "@goat2/client/memory";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import type { CommandBody } from "./frames.ts";
import { readProvidersSnapshot } from "./usageMethods.ts";
import { Goat2WireError, type makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type Input<T extends CommandBody["type"]> = Omit<Extract<CommandBody, { type: T }>, "type">;

export function subscribeGoat2Memory(wire: Wire) {
  return wire.subscribe({ type: "subscribe_memory" }).pipe(
    Stream.filter((frame) => frame.type === "memory_status"),
    Stream.map((frame) => decodeGoat2MemoryStatus(frame.status)),
  );
}

function command<K extends keyof CommandValue>(wire: Wire, body: CommandBody, key: K) {
  return wire.command(body).pipe(Effect.flatMap((value) => {
    const result = value?.[key];
    const isList = key === "memoryFiles" || key === "memoryHistoryRuns";
    const valid = isList ? Array.isArray(result) : result !== null && typeof result === "object" && !Array.isArray(result);
    return !valid
      ? Effect.fail(new Goat2WireError({ message: `Host did not return ${String(key)}` }))
      : Effect.succeed(result as NonNullable<CommandValue[K]>);
  }));
}

export function listGoat2MemoryExternalSources(wire: Wire) {
  return command(wire, { type: "memory_external_sources" }, "memoryExternalSources");
}

export function listGoat2MemoryFiles(wire: Wire, input: Input<"memory_list_files"> = {}) {
  return command(wire, { ...input, type: "memory_list_files" }, "memoryFiles");
}
export function readGoat2MemoryFile(wire: Wire, input: Input<"memory_read_file">) {
  return command(wire, { ...input, type: "memory_read_file" }, "memoryFile");
}
export function writeGoat2MemoryFile(wire: Wire, input: Input<"memory_write_file">) {
  return command(wire, { ...input, type: "memory_write_file" }, "memoryEdit");
}
export function searchGoat2Memory(wire: Wire, input: Input<"memory_search">) {
  return command(wire, { ...input, type: "memory_search" }, "memorySearch");
}
export function listGoat2MemoryHistoryRuns(wire: Wire, input: Input<"memory_list_history_runs"> = {}) {
  return command(wire, { ...input, type: "memory_list_history_runs" }, "memoryHistoryRuns");
}
export function getGoat2MemoryEffectivePrompt(wire: Wire, input: Input<"memory_effective_prompt"> = {}) {
  return command(wire, { ...input, type: "memory_effective_prompt" }, "memoryEffectivePrompt");
}
export function removeGoat2MemoryFile(wire: Wire, input: Input<"memory_remove_file">) {
  return command(wire, { ...input, type: "memory_remove_file" }, "memoryRemove");
}
export function forgetGoat2Memory(wire: Wire, input: Input<"memory_forget">) {
  return command(wire, { ...input, type: "memory_forget" }, "memoryForget");
}
export function resetGoat2BotMemory(wire: Wire, input: Input<"reset_bot_memory">) {
  return command(wire, { ...input, type: "reset_bot_memory" }, "botMemoryReset");
}
export function clearGoat2Session(wire: Wire, input: Input<"clear_session">) {
  return command(wire, { ...input, type: "clear_session" }, "sessionCleared");
}

/**
 * Capability in phone_hello: this host's phone policy accepts the person's memory and Dreaming settings from a
 * paired phone holding settings:write (crates/goat2-host-ws/src/ws/phone_live_view.rs PHONE_CAP_MEMORY_SETTINGS,
 * #5921). An older host refuses those update_settings frames, so the phone shows the controls read-only.
 */
export const GOAT2_MEMORY_SETTINGS_CAPABILITY = "host_memory_settings";

export const GOAT2_MEMORY_SETTINGS_METHODS = {
  subscribe: "goat2.memory.subscribeSettings",
  update: "goat2.memory.updateSettings",
  dreamProviders: "goat2.memory.dreamProviders",
} as const;

/** The memory and Dreaming choices a paired phone reads from the settings feed (HostSettings defaults when absent). */
export interface Goat2MemorySettings {
  readonly memoryEnabled: boolean;
  readonly episodicRetention: MemoryEpisodicRetention;
  readonly dreamEnabled: boolean;
  readonly dreamRequireL1Approval: boolean;
  /** Provider instances the person allowed to receive memory for Dreaming; empty keeps Dreaming local. */
  readonly dreamAuthorizedProviders: readonly string[];
}

export type Goat2MemorySettingsState =
  | { readonly state: "writable"; readonly settings: Goat2MemorySettings }
  /** The host accepts these writes from phones, but this pairing lacks settings:write. */
  | { readonly state: "no_permission"; readonly settings: Goat2MemorySettings }
  /** The host predates phone memory settings and refuses them. */
  | { readonly state: "outdated"; readonly settings: Goat2MemorySettings };

export interface Goat2MemorySettingsPatch {
  readonly memoryEnabled?: boolean;
  readonly memoryEpisodicRetention?: MemoryEpisodicRetention;
  readonly memoryDreamEnabled?: boolean;
  readonly memoryDreamRequireL1Approval?: boolean;
  readonly memoryDreamAuthorizedProviders?: readonly string[];
}

/** A provider the person can grant or revoke Dreaming consent for. */
export interface Goat2DreamProvider {
  readonly instanceId: string;
  readonly name: string;
  /** Signed in and ready, so the person may grant it; a revoked or unready one only shows while it holds a grant. */
  readonly canAuthorize: boolean;
}

export function goat2MemorySettingsFrom(settings: HostSettings): Goat2MemorySettings {
  return {
    memoryEnabled: settings.memoryEnabled ?? true,
    episodicRetention: settings.memoryEpisodicRetention ?? "90d",
    dreamEnabled: settings.memoryDreamEnabled ?? true,
    dreamRequireL1Approval: settings.memoryDreamRequireL1Approval ?? true,
    dreamAuthorizedProviders: [...(settings.memoryDreamAuthorizedProviders ?? [])],
  };
}

function sameMemorySettings(a: Goat2MemorySettingsState, b: Goat2MemorySettingsState): boolean {
  return a.state === b.state && JSON.stringify(a.settings) === JSON.stringify(b.settings);
}

/** The paired host's memory and Dreaming settings, every change, with whether this phone may change them. */
export function subscribeGoat2MemorySettings(wire: Wire): Stream.Stream<Goat2MemorySettingsState, unknown> {
  return Stream.unwrap(
    wire.hello.pipe(
      Effect.map((hello) => {
        const supported = hello.hello.capabilities.includes(GOAT2_MEMORY_SETTINGS_CAPABILITY);
        const canWrite = hello.scopes === undefined || hello.scopes.includes("settings:write");
        const state: Goat2MemorySettingsState["state"] = !supported ? "outdated" : canWrite ? "writable" : "no_permission";
        return wire.subscribe({ type: "subscribe_settings" }).pipe(
          Stream.filter((frame) => frame.type === "settings"),
          Stream.map((frame): Goat2MemorySettingsState => ({
            state,
            settings: goat2MemorySettingsFrom(frame.type === "settings" ? frame.settings : ({} as HostSettings)),
          })),
          Stream.changesWith(sameMemorySettings),
        );
      }),
    ),
  );
}

/** Sends the phone-safe memory fields as one update_settings; the settings feed then shows what the host kept. */
export function updateGoat2MemorySettings(wire: Wire, patch: Goat2MemorySettingsPatch) {
  const body = {
    type: "update_settings" as const,
    ...(patch.memoryEnabled !== undefined ? { memoryEnabled: patch.memoryEnabled } : {}),
    ...(patch.memoryEpisodicRetention !== undefined ? { memoryEpisodicRetention: patch.memoryEpisodicRetention } : {}),
    ...(patch.memoryDreamEnabled !== undefined ? { memoryDreamEnabled: patch.memoryDreamEnabled } : {}),
    ...(patch.memoryDreamRequireL1Approval !== undefined ? { memoryDreamRequireL1Approval: patch.memoryDreamRequireL1Approval } : {}),
    ...(patch.memoryDreamAuthorizedProviders !== undefined
      ? { memoryDreamAuthorizedProviders: [...patch.memoryDreamAuthorizedProviders] }
      : {}),
  };
  if (Object.keys(body).length === 1) {
    return Effect.fail(new Goat2WireError({ message: "No memory settings were provided." }));
  }
  return wire.command(body).pipe(Effect.asVoid);
}

function dreamProviderName(entry: ServerProviderEntry): string {
  if (entry.driver === "acpRegistry") return entry.displayName ?? entry.acpAgentId ?? entry.instanceId;
  const name = driverDisplayLabel(entry.driver);
  return entry.displayName ? `${name} \u00b7 ${entry.displayName}` : name;
}

/** Same rule as web Settings > Memory: a signed-in (or routed) provider whose check is ready may be granted. */
export function goat2DreamProviderCanAuthorize(entry: ServerProviderEntry): boolean {
  const auth = entry.probe.auth;
  const signedIn = auth.status === "authenticated" || (auth.status === "unknown" && Boolean(auth.endpoint));
  const blocked = auth.expired === true || auth.planRequired === true || Boolean(auth.action);
  return entry.enabled && entry.probe.installed && entry.probe.cli !== "missing" && entry.probe.status === "ready" && signedIn && !blocked;
}

/** The host's providers as Dreaming consent rows. */
export function readGoat2DreamProviders(wire: Wire) {
  return readProvidersSnapshot(wire).pipe(
    Effect.map((entries): readonly Goat2DreamProvider[] =>
      entries.map((entry) => ({
        instanceId: entry.instanceId,
        name: dreamProviderName(entry),
        canAuthorize: goat2DreamProviderCanAuthorize(entry),
      })),
    ),
  );
}

export interface Goat2MemoryClient {
  "goat2.memory.externalSources"(): ReturnType<typeof listGoat2MemoryExternalSources>;
  [GOAT2_MEMORY_METHODS.status](): ReturnType<typeof subscribeGoat2Memory>;
  [GOAT2_MEMORY_METHODS.listFiles](input?: Input<"memory_list_files">): ReturnType<typeof listGoat2MemoryFiles>;
  [GOAT2_MEMORY_METHODS.readFile](input: Input<"memory_read_file">): ReturnType<typeof readGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.writeFile](input: Input<"memory_write_file">): ReturnType<typeof writeGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.search](input: Input<"memory_search">): ReturnType<typeof searchGoat2Memory>;
  [GOAT2_MEMORY_METHODS.listHistoryRuns](input?: Input<"memory_list_history_runs">): ReturnType<typeof listGoat2MemoryHistoryRuns>;
  [GOAT2_MEMORY_METHODS.effectivePrompt](input?: Input<"memory_effective_prompt">): ReturnType<typeof getGoat2MemoryEffectivePrompt>;
  [GOAT2_MEMORY_METHODS.removeFile](input: Input<"memory_remove_file">): ReturnType<typeof removeGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.forget](input: Input<"memory_forget">): ReturnType<typeof forgetGoat2Memory>;
  [GOAT2_MEMORY_METHODS.resetBotMemory](input: Input<"reset_bot_memory">): ReturnType<typeof resetGoat2BotMemory>;
  [GOAT2_MEMORY_SETTINGS_METHODS.subscribe](): ReturnType<typeof subscribeGoat2MemorySettings>;
  [GOAT2_MEMORY_SETTINGS_METHODS.update](input: Goat2MemorySettingsPatch): ReturnType<typeof updateGoat2MemorySettings>;
  [GOAT2_MEMORY_SETTINGS_METHODS.dreamProviders](): ReturnType<typeof readGoat2DreamProviders>;
}

export interface Goat2SessionClient {
  [GOAT2_SESSION_METHODS.clearSession](input: Input<"clear_session">): ReturnType<typeof clearGoat2Session>;
}

export const registerGoat2MemoryMethods = () => ({
  "goat2.memory.externalSources": (wire: Wire) => listGoat2MemoryExternalSources(wire),
  [GOAT2_MEMORY_METHODS.status]: (wire: Wire) => subscribeGoat2Memory(wire),
  [GOAT2_MEMORY_METHODS.listFiles]: (wire: Wire, input: unknown) => listGoat2MemoryFiles(wire, input as Input<"memory_list_files"> | undefined),
  [GOAT2_MEMORY_METHODS.readFile]: (wire: Wire, input: unknown) => readGoat2MemoryFile(wire, input as Input<"memory_read_file">),
  [GOAT2_MEMORY_METHODS.writeFile]: (wire: Wire, input: unknown) => writeGoat2MemoryFile(wire, input as Input<"memory_write_file">),
  [GOAT2_MEMORY_METHODS.search]: (wire: Wire, input: unknown) => searchGoat2Memory(wire, input as Input<"memory_search">),
  [GOAT2_MEMORY_METHODS.listHistoryRuns]: (wire: Wire, input: unknown) => listGoat2MemoryHistoryRuns(wire, input as Input<"memory_list_history_runs"> | undefined),
  [GOAT2_MEMORY_METHODS.effectivePrompt]: (wire: Wire, input: unknown) => getGoat2MemoryEffectivePrompt(wire, input as Input<"memory_effective_prompt"> | undefined),
  [GOAT2_MEMORY_METHODS.removeFile]: (wire: Wire, input: unknown) => removeGoat2MemoryFile(wire, input as Input<"memory_remove_file">),
  [GOAT2_MEMORY_METHODS.forget]: (wire: Wire, input: unknown) => forgetGoat2Memory(wire, input as Input<"memory_forget">),
  [GOAT2_MEMORY_METHODS.resetBotMemory]: (wire: Wire, input: unknown) => resetGoat2BotMemory(wire, input as Input<"reset_bot_memory">),
  [GOAT2_MEMORY_SETTINGS_METHODS.subscribe]: (wire: Wire) => subscribeGoat2MemorySettings(wire),
  [GOAT2_MEMORY_SETTINGS_METHODS.update]: (wire: Wire, input: unknown) => updateGoat2MemorySettings(wire, (input ?? {}) as Goat2MemorySettingsPatch),
  [GOAT2_MEMORY_SETTINGS_METHODS.dreamProviders]: (wire: Wire) => readGoat2DreamProviders(wire),
});

export const registerGoat2SessionMethods = () => ({
  [GOAT2_SESSION_METHODS.clearSession]: (wire: Wire, input: unknown) => clearGoat2Session(wire, input as Input<"clear_session">),
});
