// GOAT 2 seam: the one place provider data enters the lifted v1 provider screens (P2-M).
//
// The lifted v1 code reads providers through v1 atoms (state/server.ts serverEnvironment.*) and calls v1 WS methods.
// The GOAT 2 app installs a ProviderPort that answers those methods from the GOAT 2 host (or the fake host scene) and
// pushes provider entries; this file turns entries into v1 ServerProvider values (decoded with the lifted v1 schema,
// so a malformed host value fails here, visibly) and owns the atoms the seam modules share.
import {
  ServerProvider,
  type ServerProvider as ServerProviderType,
  type ServerSettings,
  DEFAULT_SERVER_SETTINGS,
  ProviderInstanceId,
  isUnconfiguredDefaultInstanceEnabled,
} from "@goat2/contracts";
import * as Equal from "effect/Equal";
import * as Schema from "effect/Schema";
import { Atom } from "effect/reactivity";
import type { ProviderPortMethod, ProviderPortStream } from "./surfaces.types.ts";
import {
  droppedProviderFieldsWarning,
  formatProviderInstanceIdForLog,
  isProviderRecord as isRecord,
  providerSchemaErrorField,
  sanitizeNullableString,
  sanitizeOptionalString,
  sanitizeProviderAuthFields,
  sanitizeProviderCli,
  sanitizeProviderList,
  sanitizeProviderModel,
  sanitizeProviderSetup,
  sanitizeProviderSkill,
  sanitizeProviderSlashCommand,
  sanitizeProviderWorkspaceSnapshot,
} from "@goat2/client";

/** GOAT 2 ProviderProbeResult (crates/goat2-contracts/src/probe.rs on goat2_contracts); v1 ServerProvider subset. */
export interface Goat2ProviderProbe {
  readonly installed: boolean;
  readonly version: string | null;
  readonly installedVersion?: string | null;
  readonly cli?: "present" | "missing" | "none";
  readonly binaryPath?: string;
  readonly status: "ready" | "warning" | "error" | "disabled";
  readonly auth: {
    readonly status: "authenticated" | "unauthenticated" | "unknown";
    readonly type?: string;
    readonly label?: string;
    readonly email?: string;
    readonly action?: {
      readonly elicitationId: string;
      readonly url: string;
      readonly message: string;
      readonly createdAt?: string;
      readonly expiresAt?: string;
    };
    readonly canLogout?: boolean;
  };
  readonly models: ReadonlyArray<{
    readonly slug: string;
    readonly name: string;
    readonly shortName?: string;
    readonly subProvider?: string;
    readonly isCustom: boolean;
    readonly isDefault?: boolean;
    readonly capabilities: unknown;
  }>;
  readonly slashCommands?: ServerProviderType["slashCommands"];
  readonly skills?: ServerProviderType["skills"];
  readonly checkedAt: string;
  readonly message?: string;
}

/** One provider instance as the GOAT 2 host reports it (P2-M wire proposal: providers frame entry). */
export interface Goat2ProviderEntry {
  readonly instanceId: string;
  readonly driver: string;
  readonly displayName?: string;
  readonly accountName?: string;
  readonly enabled: boolean;
  readonly acpAgentId?: string;
  readonly badgeLabel?: string;
  readonly setup?: { readonly canAuthenticate: boolean; readonly canInstall: boolean; readonly documentationUrl?: string };
  readonly probe: Goat2ProviderProbe;
  readonly workspaceSnapshots?: ServerProviderType["workspaceSnapshots"];
  readonly catalogDigest?: string;
  /** Running sign-in / install flow (wire ServerProviderEntry.authFlow / .install); read by the port's watch streams. */
  readonly authFlow?: unknown;
  readonly install?: unknown;
}

/** v1 WS method names the lifted provider screens call (packages/contracts/src/rpc.ts WS_METHODS) plus
 * goat2.setProviderInstance; one definition, shared with GOAT 2 code through surfaces.types.ts. */
export type Goat2ProviderMethod = ProviderPortMethod;
export type Goat2ProviderStream = ProviderPortStream;

export interface ProviderPort {
  /** Calls listener with the full provider list now (if known) and on every change. */
  readonly subscribe: (listener: (entries: ReadonlyArray<Goat2ProviderEntry>) => void) => () => void;
  /** Answers a v1 method; rejects with an Error whose message is shown to the person. */
  readonly call: (method: Goat2ProviderMethod, payload: unknown) => Promise<unknown>;
  /** Streams a v1 subscription's values (auth flow, install progress). */
  readonly watch: (method: Goat2ProviderStream, payload: unknown, listener: (value: unknown) => void) => () => void;
}

let port: ProviderPort | null = null;
const portListeners = new Set<() => void>();

/** The GOAT 2 app calls this once its host (or the fake host scene) is ready. */
export function installProviderPort(next: ProviderPort | null): void {
  port = next;
  for (const listener of portListeners) listener();
}

export function currentProviderPort(): ProviderPort {
  if (!port) throw new Error("GOAT is not connected to its host yet.");
  return port;
}

export function onProviderPortChange(listener: () => void): () => void {
  portListeners.add(listener);
  return () => portListeners.delete(listener);
}

const decodeServerProvider = Schema.decodeUnknownSync(ServerProvider);

/** v1 ServerProvider from a GOAT 2 entry; fields v1 has and GOAT 2 does not stay at their v1 defaults. */
export function toServerProvider(entry: Goat2ProviderEntry): ServerProviderType {
  if (!isRecord(entry) || !isRecord(entry.probe)) {
    throw new Error('Invalid provider entry at ["probe"]');
  }
  const { probe } = entry;
  const dropped: string[] = [];
  const displayName = sanitizeOptionalString(entry.displayName, "displayName", dropped);
  const accountName = sanitizeOptionalString(entry.accountName, "accountName", dropped);
  const badgeLabel = sanitizeOptionalString(entry.badgeLabel, "badgeLabel", dropped);
  const catalogDigest = sanitizeOptionalString(entry.catalogDigest, "catalogDigest", dropped);
  const version = sanitizeNullableString(probe.version, "version", dropped);
  const installedVersion =
    probe.installedVersion !== undefined
      ? sanitizeNullableString(probe.installedVersion, "installedVersion", dropped)
      : undefined;
  const message = sanitizeOptionalString(probe.message, "message", dropped);
  const cli = sanitizeProviderCli(probe.cli, dropped);
  const setup = sanitizeProviderSetup(entry.setup, dropped);
  const auth = isRecord(probe.auth) ? { status: probe.auth.status, ...sanitizeProviderAuthFields(probe.auth, dropped) } : probe.auth;
  const models = Array.isArray(probe.models) ? sanitizeProviderList(probe.models, sanitizeProviderModel, dropped) : probe.models;
  const slashCommands = Array.isArray(probe.slashCommands)
    ? sanitizeProviderList(probe.slashCommands, sanitizeProviderSlashCommand, dropped)
    : [];
  const skills = Array.isArray(probe.skills) ? sanitizeProviderList(probe.skills, sanitizeProviderSkill, dropped) : [];
  const workspaceSnapshots = Array.isArray(entry.workspaceSnapshots)
    ? sanitizeProviderList(entry.workspaceSnapshots, sanitizeProviderWorkspaceSnapshot, dropped)
    : undefined;

  const warning = droppedProviderFieldsWarning(entry.instanceId, dropped);
  if (warning !== null) console.warn(warning);

  return decodeServerProvider({
    executionLocation: "local",
    instanceId: entry.instanceId,
    driver: entry.driver,
    ...(displayName !== undefined ? { displayName } : {}),
    ...(accountName !== undefined ? { accountName } : {}),
    ...(badgeLabel !== undefined ? { badgeLabel } : {}),
    ...(setup !== undefined ? { setup } : {}),
    enabled: entry.enabled,
    installed: probe.installed,
    version,
    ...(installedVersion !== undefined ? { installedVersion } : {}),
    status: probe.status,
    auth,
    checkedAt: probe.checkedAt,
    ...(message !== undefined ? { message } : {}),
    ...(cli !== undefined ? { cli, cliCheckedAt: probe.checkedAt } : {}),
    models,
    slashCommands,
    skills,
    ...(workspaceSnapshots !== undefined ? { workspaceSnapshots } : {}),
    ...(catalogDigest !== undefined ? { catalogDigest } : {}),
  });
}

/** Decode one GOAT 2 entry into a v1 ServerProvider; returns null with one console.warn on failure. */
export function tryToServerProvider(entry: Goat2ProviderEntry): ServerProviderType | null {
  try {
    return toServerProvider(entry);
  } catch (error) {
    const instanceId = formatProviderInstanceIdForLog(isRecord(entry) ? entry.instanceId : undefined);
    const field = providerSchemaErrorField(error);
    console.warn(`[goat2] Skipping malformed provider entry ${instanceId} (${field})`);
    return null;
  }
}

/** Decode each entry separately so one bad entry never drops the provider list. */
export function decodeServerProviders(entries: ReadonlyArray<Goat2ProviderEntry>): ServerProviderType[] {
  const out: ServerProviderType[] = [];
  for (const entry of entries) {
    const decoded = tryToServerProvider(entry);
    if (decoded !== null) out.push(decoded);
  }
  return out;
}

export function reuseUnchanged<T>(previous: unknown, next: T): T {
  if (Object.is(previous, next)) return next;
  if (
    typeof previous !== "object" ||
    typeof next !== "object" ||
    previous === null ||
    next === null ||
    Array.isArray(previous) !== Array.isArray(next)
  ) {
    return next;
  }
  if (Array.isArray(next)) {
    const before = previous as ReadonlyArray<unknown>;
    let merged: Array<unknown> | undefined = before.length === next.length ? undefined : [];
    for (let index = 0; index < next.length; index += 1) {
      const reused = reuseUnchanged(before[index], next[index]);
      if (merged !== undefined) merged.push(reused);
      else if (reused !== before[index]) {
        merged = before.slice(0, index);
        merged.push(reused);
      }
    }
    return (merged === undefined ? previous : merged) as T;
  }
  if (Equal.isEqual(next)) return (Equal.equals(previous, next) ? previous : next) as T;
  if (Object.getPrototypeOf(next) !== Object.prototype) return next;
  const before = previous as Record<string, unknown>;
  const after = next as Record<string, unknown>;
  let afterKeys = 0;
  let merged: Record<string, unknown> | undefined;
  for (const key in after) {
    if (!Object.hasOwn(after, key)) continue;
    afterKeys += 1;
    const reused = reuseUnchanged(before[key], after[key]);
    if (merged !== undefined) merged[key] = reused;
    else if (reused !== before[key] || !Object.hasOwn(before, key)) {
      merged = {};
      for (const earlier in after) {
        if (earlier === key) break;
        if (Object.hasOwn(after, earlier)) merged[earlier] = before[earlier];
      }
      merged[key] = reused;
    }
  }
  if (merged !== undefined) return merged as T;
  let beforeKeys = 0;
  for (const key in before) if (Object.hasOwn(before, key)) beforeKeys += 1;
  if (beforeKeys === afterKeys) return previous as T;
  const shrunk: Record<string, unknown> = {};
  for (const key in after) if (Object.hasOwn(after, key)) shrunk[key] = before[key];
  return shrunk as T;
}

const PROVIDER_CHECK_STAMP_KEYS: ReadonlySet<string> = new Set(["checkedAt", "cliCheckedAt"]);

function differsOnlyInCheckStamps(previous: unknown, next: unknown): boolean {
  if (
    typeof previous !== "object" ||
    typeof next !== "object" ||
    previous === null ||
    next === null ||
    Array.isArray(previous) ||
    Array.isArray(next)
  ) {
    return false;
  }
  const before = previous as Record<string, unknown>;
  const after = next as Record<string, unknown>;
  for (const key in after) {
    if (!Object.hasOwn(after, key) || PROVIDER_CHECK_STAMP_KEYS.has(key)) continue;
    if (!Object.hasOwn(before, key) || before[key] !== after[key]) return false;
  }
  for (const key in before) {
    if (!Object.hasOwn(before, key) || PROVIDER_CHECK_STAMP_KEYS.has(key)) continue;
    if (!Object.hasOwn(after, key)) return false;
  }
  return true;
}

export function reuseUnchangedProviders<T>(previous: unknown, next: T): T {
  const reused = reuseUnchanged(previous, next);
  if (reused === previous || !Array.isArray(previous) || !Array.isArray(reused)) return reused;
  const before = previous as ReadonlyArray<unknown>;
  const after = reused as ReadonlyArray<unknown>;
  let merged: Array<unknown> | undefined = before.length === after.length ? undefined : [];
  for (let index = 0; index < after.length; index += 1) {
    const item =
      after[index] !== before[index] && differsOnlyInCheckStamps(before[index], after[index])
        ? before[index]
        : after[index];
    if (merged !== undefined) merged.push(item);
    else if (item !== before[index]) {
      merged = before.slice(0, index);
      merged.push(item);
    }
  }
  return (merged === undefined ? previous : merged) as T;
}

/** The host's provider list as v1 ServerProviders; null until the first list arrives. */
export const goat2ProvidersAtom: Atom.Atom<ReadonlyArray<ServerProviderType> | null> = Atom.make(
  (get): ReadonlyArray<ServerProviderType> | null => {
    let unsubscribe = () => {};
    let previous: ReadonlyArray<ServerProviderType> | null = null;
    const attach = () => {
      unsubscribe();
      unsubscribe = port
        ? port.subscribe((entries) => {
            const list = Array.isArray(entries) ? entries : [];
            const validEntries: Goat2ProviderEntry[] = [];
            const decoded: ServerProviderType[] = [];
            for (const entry of list) {
              const provider = tryToServerProvider(entry);
              if (provider !== null) {
                decoded.push(provider);
                validEntries.push(entry);
              }
            }
            const checkedAt =
              validEntries[0]?.probe.checkedAt ?? new Date().toISOString();
            const placeholders = unservedPlaceholders(validEntries, checkedAt);
            for (const placeholder of placeholders) {
              const provider = tryToServerProvider(placeholder);
              if (provider !== null) {
                decoded.push(provider);
                validEntries.push(placeholder);
              }
            }
            get.set(goat2SettingsAtom, withHostInstances(get.once(goat2SettingsAtom), validEntries));
            const next = previous !== null ? reuseUnchanged(previous, decoded) : decoded;
            if (next === previous) return;
            previous = next;
            get.setSelf<ReadonlyArray<ServerProviderType> | null>(next);
          })
        : () => {};
    };
    const stop = onProviderPortChange(attach);
    attach();
    get.addFinalizer(() => {
      stop();
      unsubscribe();
    });
    return null;
  },
).pipe(Atom.keepAlive, Atom.withLabel("goat2:providers"));

/**
 * Drivers v1 lists (providerDriverMeta.ts) that the host does not report. The host lists only drivers built into it
 * (lane E providers module); v1 would show such a slot as "Waiting for the server" forever, so each shows switched off
 * with the reason. Host-reported entries always win.
 *  - v1's cloud defaults (Claude Cloud and Devin Cloud) follow their local sibling (contracts settings.ts
 *    CLOUD_SIBLING_DRIVERS); GOAT 2 runs cloud providers in a later part (PRD part2/providers).
 *  - The eleven local kinds with a default instance (ACP registry agents appear only once added) arrive as their drivers
 *    merge into the host.
 */
export const GOAT2_CLOUD_DRIVERS = ["claudeCloud", "devinCloud"] as const;
export const GOAT2_LOCAL_DRIVERS: Readonly<Record<string, string>> = {
  codex: "Codex", claudeAgent: "Claude", grok: "Grok", fx: "fx", antigravity: "Antigravity", opencode: "OpenCode",
  muse: "Muse", pi: "Pi", omo: "OmO", mhc: "mhc",
};
export function unservedPlaceholders(entries: ReadonlyArray<Goat2ProviderEntry>, checkedAt: string): Goat2ProviderEntry[] {
  const missing = (driver: string) => !entries.some((e) => e.driver === driver);
  const placeholder = (driver: string, message: string): Goat2ProviderEntry => ({
    instanceId: driver,
    driver,
    enabled: false,
    probe: { installed: false, version: null, status: "disabled", auth: { status: "unknown" }, models: [], checkedAt, message },
  });
  return [
    ...Object.entries(GOAT2_LOCAL_DRIVERS).filter(([driver]) => missing(driver))
      .map(([driver, label]) => placeholder(driver, `This GOAT build does not include the ${label} driver yet.`)),
    ...GOAT2_CLOUD_DRIVERS.filter(missing).map((driver) => placeholder(driver, "Cloud providers come in a later GOAT 2 release.")),
  ];
}

/**
 * v1's provider settings list rows from settings.providerInstances (plus each driver's default slot,
 * ProviderSettingsPanel.tsx:763-830). On GOAT 2 the host owns the instances and every providers frame is the full list,
 * so the list replaces them: an instance the host no longer reports is removed, and driver, enablement, display name
 * and the ACP registry agent (v1 acpRegistry config.agentId) are the host's, including a cleared name. Other config
 * fields on an instance the host still reports stay. An enabled, unnamed default slot is implicit, as in v1.
 */
export function withHostInstances(settings: ServerSettings, entries: ReadonlyArray<Goat2ProviderEntry>): ServerSettings {
  type Instance = ServerSettings["providerInstances"][keyof ServerSettings["providerInstances"]];
  const previous = settings.providerInstances as Record<string, Instance>;
  const instances: Record<string, Instance> = {};
  for (const [id, instance] of Object.entries(previous)) {
    const config = instance.config as { agentId?: unknown } | undefined;
    if (["cursor", "cursorCloud", "gemini", "gemini-cli", "geminiCli"].includes(instance.driver)
      || (instance.driver === "acpRegistry" && config?.agentId === "gemini")) instances[id] = instance;
  }
  for (const entry of entries) {
    const existing = previous[entry.instanceId];
    const { displayName: _name, config: oldConfig, ...kept } = (existing ?? {}) as Instance & { displayName?: string; config?: unknown };
    const { agentId: _agent, ...otherConfig } = (oldConfig && typeof oldConfig === "object" ? oldConfig : {}) as Record<string, unknown>;
    const { driver: _driver, enabled: _enabled, ...otherFields } = kept as Record<string, unknown>;
    // v1 lists an unconfigured default slot only for its enabled-by-default drivers (Codex, Claude); every other
    // instance the host reports is configured here, so it gets a row as it would in v1 once set up. A default slot
    // with config of its own set in this window stays configured, so that config is kept.
    if (entry.instanceId === entry.driver && entry.enabled && !entry.displayName && !entry.acpAgentId
      && Object.keys(otherConfig).length === 0 && Object.keys(otherFields).length === 0
      && isUnconfiguredDefaultInstanceEnabled(ProviderInstanceId.make(entry.instanceId))) continue;
    const config = entry.acpAgentId ? { ...otherConfig, agentId: entry.acpAgentId } : Object.keys(otherConfig).length > 0 ? otherConfig : undefined;
    instances[entry.instanceId] = {
      ...kept,
      driver: entry.driver as Instance["driver"],
      enabled: entry.enabled,
      ...(entry.displayName ? { displayName: entry.displayName } : {}),
      ...(config !== undefined ? { config } : {}),
    } as Instance;
  }
  const same = Object.keys(instances).length === Object.keys(previous).length
    && Object.entries(instances).every(([id, next]) => JSON.stringify(next) === JSON.stringify(previous[id]));
  return same ? settings : { ...settings, providerInstances: instances as ServerSettings["providerInstances"] };
}

/** Server settings the provider screens read and write (favorites, provider instances). */
export const goat2SettingsAtom: Atom.Writable<ServerSettings, ServerSettings> = Atom.make<ServerSettings>(
  DEFAULT_SERVER_SETTINGS,
).pipe(Atom.keepAlive, Atom.withLabel("goat2:server-settings"));
