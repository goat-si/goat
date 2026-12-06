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
} from "@goat/contracts";
import * as Schema from "effect/Schema";
import { Atom } from "effect/reactivity";
import type { ProviderPortMethod, ProviderPortStream } from "./surfaces.types.ts";
import { safeHttpUrl } from "../../../lib/safeHttpUrl.ts";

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

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const trimNonEmpty = (value: unknown): string | undefined => {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
};

const VALID_CLI_STATES = new Set(["present", "missing", "none"]);

const formatInstanceIdForLog = (raw: unknown): string => {
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) return "<unknown>";
  const cleaned = trimmed.replace(/[\u0000-\u001f\u007f]+/g, " ");
  return cleaned.length > 64 ? `${cleaned.slice(0, 64)}…` : cleaned;
};

function sanitizeNullableString(raw: unknown, field: string, dropped: string[]): string | null {
  if (raw === null || raw === undefined) return null;
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) {
    dropped.push(field);
    return null;
  }
  return trimmed;
}

function sanitizeOptionalString(raw: unknown, field: string, dropped: string[]): string | undefined {
  if (raw === undefined) return undefined;
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) {
    dropped.push(field);
    return undefined;
  }
  return trimmed;
}

function extractSchemaField(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  const pathMatch = /at\s+\[([^\]]+)\]/.exec(message);
  if (pathMatch?.[1]) {
    const cleaned = pathMatch[1]
      .split(",")
      .map((part) => part.trim().replace(/^["']|["']$/g, ""))
      .filter((part) => part.length > 0)
      .join(".");
    if (cleaned.length > 0) return cleaned;
  }
  return "entry";
}

function sanitizeAuth(raw: unknown, dropped: string[]) {
  if (!isRecord(raw)) return raw;
  const type = sanitizeOptionalString(raw.type, "auth.type", dropped);
  const label = sanitizeOptionalString(raw.label, "auth.label", dropped);
  const email = sanitizeOptionalString(raw.email, "auth.email", dropped);
  const profileId = sanitizeOptionalString(raw.profileId, "auth.profileId", dropped);
  const workspaceId = sanitizeOptionalString(raw.workspaceId, "auth.workspaceId", dropped);
  const endpoint = sanitizeOptionalString(raw.endpoint, "auth.endpoint", dropped);
  let action: unknown;
  if (raw.action !== undefined) {
    if (isRecord(raw.action)) {
      const elicitationId = trimNonEmpty(raw.action.elicitationId);
      const url = safeHttpUrl(raw.action.url);
      const message = trimNonEmpty(raw.action.message);
      if (elicitationId !== undefined && url !== null && message !== undefined) {
        const createdAt = sanitizeOptionalString(raw.action.createdAt, "auth.action.createdAt", dropped);
        const expiresAt = sanitizeOptionalString(raw.action.expiresAt, "auth.action.expiresAt", dropped);
        action = {
          elicitationId,
          url,
          message,
          ...(createdAt !== undefined ? { createdAt } : {}),
          ...(expiresAt !== undefined ? { expiresAt } : {}),
        };
      } else {
        dropped.push("auth.action");
      }
    } else {
      dropped.push("auth.action");
    }
  }
  return {
    status: raw.status,
    ...(type !== undefined ? { type } : {}),
    ...(label !== undefined ? { label } : {}),
    ...(email !== undefined ? { email } : {}),
    ...(action !== undefined ? { action } : {}),
    ...(typeof raw.canLogout === "boolean" ? { canLogout: raw.canLogout } : {}),
    ...(typeof raw.subscriptionSharing === "boolean" ? { subscriptionSharing: raw.subscriptionSharing } : {}),
    ...(profileId !== undefined ? { profileId } : {}),
    ...(workspaceId !== undefined ? { workspaceId } : {}),
    ...(endpoint !== undefined ? { endpoint } : {}),
  };
}

function sanitizeOptionDescriptor(raw: unknown, dropped: string[]) {
  if (!isRecord(raw)) {
    dropped.push("models.capabilities.optionDescriptors");
    return null;
  }
  const id = trimNonEmpty(raw.id);
  const label = trimNonEmpty(raw.label);
  if (id === undefined || label === undefined) {
    dropped.push("models.capabilities.optionDescriptors");
    return null;
  }
  const description = sanitizeOptionalString(raw.description, "models.capabilities.optionDescriptors.description", dropped);
  if (raw.type === "boolean") {
    return {
      type: "boolean" as const,
      id,
      label,
      ...(description !== undefined ? { description } : {}),
      ...(typeof raw.currentValue === "boolean" ? { currentValue: raw.currentValue } : {}),
    };
  }
  if (raw.type !== "select" || !Array.isArray(raw.options)) {
    dropped.push("models.capabilities.optionDescriptors");
    return null;
  }
  const options = [];
  for (const choice of raw.options) {
    if (!isRecord(choice)) {
      dropped.push("models.capabilities.optionDescriptors.options");
      continue;
    }
    const choiceId = trimNonEmpty(choice.id);
    const choiceLabel = trimNonEmpty(choice.label);
    if (choiceId === undefined || choiceLabel === undefined) {
      dropped.push("models.capabilities.optionDescriptors.options");
      continue;
    }
    const choiceDescription = sanitizeOptionalString(choice.description, "models.capabilities.optionDescriptors.options.description", dropped);
    options.push({
      id: choiceId,
      label: choiceLabel,
      ...(choiceDescription !== undefined ? { description: choiceDescription } : {}),
      ...(typeof choice.isDefault === "boolean" ? { isDefault: choice.isDefault } : {}),
    });
  }
  const currentValue = sanitizeOptionalString(raw.currentValue, "models.capabilities.optionDescriptors.currentValue", dropped);
  let promptInjectedValues: string[] | undefined;
  if (Array.isArray(raw.promptInjectedValues)) {
    const cleaned = raw.promptInjectedValues.map(trimNonEmpty).filter((v): v is string => v !== undefined);
    if (cleaned.length !== raw.promptInjectedValues.length) dropped.push("models.capabilities.optionDescriptors.promptInjectedValues");
    if (cleaned.length > 0) promptInjectedValues = cleaned;
  }
  return {
    type: "select" as const,
    id,
    label,
    ...(description !== undefined ? { description } : {}),
    options,
    ...(currentValue !== undefined ? { currentValue } : {}),
    ...(promptInjectedValues !== undefined ? { promptInjectedValues } : {}),
    ...(raw.role === "reasoning" ? { role: "reasoning" as const } : {}),
  };
}

function sanitizeModel(raw: unknown, dropped: string[]) {
  if (!isRecord(raw)) {
    dropped.push("models");
    return null;
  }
  const slug = trimNonEmpty(raw.slug);
  if (slug === undefined) {
    dropped.push("models.slug");
    return null;
  }
  if (typeof raw.isCustom !== "boolean") {
    dropped.push("models.isCustom");
    return null;
  }
  const trimmedName = trimNonEmpty(raw.name);
  if (trimmedName === undefined) dropped.push("models.name");
  const name = trimmedName ?? slug;
  const shortName = sanitizeOptionalString(raw.shortName, "models.shortName", dropped);
  const subProvider = sanitizeOptionalString(raw.subProvider, "models.subProvider", dropped);
  let aliases: string[] | undefined;
  if (Array.isArray(raw.aliases)) {
    const cleaned = raw.aliases.map(trimNonEmpty).filter((v): v is string => v !== undefined);
    if (cleaned.length !== raw.aliases.length) dropped.push("models.aliases");
    if (cleaned.length > 0) aliases = cleaned;
  }
  let capabilities: unknown = null;
  if (isRecord(raw.capabilities)) {
    if (Array.isArray(raw.capabilities.optionDescriptors)) {
      capabilities = {
        optionDescriptors: raw.capabilities.optionDescriptors
          .map((item) => sanitizeOptionDescriptor(item, dropped))
          .filter((item): item is NonNullable<typeof item> => item !== null),
      };
    } else {
      capabilities = {};
    }
  }
  return {
    slug,
    name,
    ...(shortName !== undefined ? { shortName } : {}),
    ...(subProvider !== undefined ? { subProvider } : {}),
    ...(aliases !== undefined ? { aliases } : {}),
    ...(raw.badge === "new" ? { badge: "new" as const } : {}),
    isCustom: raw.isCustom,
    ...(typeof raw.isDefault === "boolean" ? { isDefault: raw.isDefault } : {}),
    ...(typeof raw.isLegacy === "boolean" ? { isLegacy: raw.isLegacy } : {}),
    ...(typeof raw.supportsTextGeneration === "boolean" ? { supportsTextGeneration: raw.supportsTextGeneration } : {}),
    capabilities,
  };
}

function sanitizeSlashCommand(raw: unknown, dropped: string[]) {
  if (!isRecord(raw)) {
    dropped.push("slashCommands");
    return null;
  }
  const name = trimNonEmpty(raw.name);
  if (name === undefined) {
    dropped.push("slashCommands.name");
    return null;
  }
  const description = sanitizeOptionalString(raw.description, "slashCommands.description", dropped);
  let input: { readonly hint: string } | undefined;
  if (isRecord(raw.input)) {
    const hint = sanitizeOptionalString(raw.input.hint, "slashCommands.input.hint", dropped);
    if (hint !== undefined) input = { hint };
  }
  return {
    name,
    ...(description !== undefined ? { description } : {}),
    ...(input !== undefined ? { input } : {}),
  };
}

function sanitizeSkill(raw: unknown, dropped: string[]) {
  if (!isRecord(raw)) {
    dropped.push("skills");
    return null;
  }
  const name = trimNonEmpty(raw.name);
  const path = trimNonEmpty(raw.path);
  if (name === undefined || path === undefined) {
    dropped.push("skills");
    return null;
  }
  if (typeof raw.enabled !== "boolean") {
    dropped.push("skills.enabled");
    return null;
  }
  const description = sanitizeOptionalString(raw.description, "skills.description", dropped);
  const scope = sanitizeOptionalString(raw.scope, "skills.scope", dropped);
  const displayName = sanitizeOptionalString(raw.displayName, "skills.displayName", dropped);
  const shortDescription = sanitizeOptionalString(raw.shortDescription, "skills.shortDescription", dropped);
  return {
    name,
    path,
    enabled: raw.enabled,
    ...(description !== undefined ? { description } : {}),
    ...(scope !== undefined ? { scope } : {}),
    ...(displayName !== undefined ? { displayName } : {}),
    ...(shortDescription !== undefined ? { shortDescription } : {}),
    ...(typeof raw.userInvocationOnly === "boolean" ? { userInvocationOnly: raw.userInvocationOnly } : {}),
    ...(typeof raw.userInvocable === "boolean" ? { userInvocable: raw.userInvocable } : {}),
  };
}

function sanitizeWorkspaceSnapshot(raw: unknown, dropped: string[]) {
  if (!isRecord(raw)) {
    dropped.push("workspaceSnapshots");
    return null;
  }
  const cwd = trimNonEmpty(raw.cwd);
  const checkedAt = trimNonEmpty(raw.checkedAt);
  if (cwd === undefined || checkedAt === undefined) {
    dropped.push("workspaceSnapshots");
    return null;
  }
  const slashCommands = Array.isArray(raw.slashCommands)
    ? raw.slashCommands.map((c) => sanitizeSlashCommand(c, dropped)).filter((c): c is NonNullable<typeof c> => c !== null)
    : [];
  const skills = Array.isArray(raw.skills)
    ? raw.skills.map((s) => sanitizeSkill(s, dropped)).filter((s): s is NonNullable<typeof s> => s !== null)
    : [];
  return {
    cwd,
    checkedAt,
    slashCommands,
    ...(typeof raw.slashCommandsPending === "boolean" ? { slashCommandsPending: raw.slashCommandsPending } : {}),
    skills,
  };
}

/** v1 ServerProvider from a GOAT 2 entry; fields v1 has and GOAT 2 does not stay at their v1 defaults. */
export function toServerProvider(entry: Goat2ProviderEntry): ServerProviderType {
  if (!isRecord(entry) || !isRecord(entry.probe)) {
    throw new Error('Invalid provider entry at ["probe"]');
  }
  const { probe } = entry;
  const dropped: string[] = [];
  const displayName = sanitizeOptionalString(entry.displayName, "displayName", dropped);
  const badgeLabel = sanitizeOptionalString(entry.badgeLabel, "badgeLabel", dropped);
  const catalogDigest = sanitizeOptionalString(entry.catalogDigest, "catalogDigest", dropped);
  const version = sanitizeNullableString(probe.version, "version", dropped);
  const installedVersion =
    probe.installedVersion !== undefined
      ? sanitizeNullableString(probe.installedVersion, "installedVersion", dropped)
      : undefined;
  const message = sanitizeOptionalString(probe.message, "message", dropped);
  const cli =
    probe.cli === undefined
      ? undefined
      : typeof probe.cli === "string" && VALID_CLI_STATES.has(probe.cli)
        ? probe.cli
        : (dropped.push("cli"), undefined);
  let setup: Goat2ProviderEntry["setup"];
  if (entry.setup !== undefined) {
    if (
      isRecord(entry.setup) &&
      typeof entry.setup.canAuthenticate === "boolean" &&
      typeof entry.setup.canInstall === "boolean"
    ) {
      let documentationUrl: string | undefined;
      if (entry.setup.documentationUrl !== undefined) {
        const safeDocUrl = safeHttpUrl(entry.setup.documentationUrl);
        if (safeDocUrl === null) {
          dropped.push("setup.documentationUrl");
        } else {
          documentationUrl = safeDocUrl;
        }
      }
      setup = {
        canAuthenticate: entry.setup.canAuthenticate,
        canInstall: entry.setup.canInstall,
        ...(documentationUrl !== undefined ? { documentationUrl } : {}),
      };
    } else {
      dropped.push("setup");
    }
  }
  const auth = sanitizeAuth(probe.auth, dropped);
  const models = Array.isArray(probe.models)
    ? probe.models.map((model) => sanitizeModel(model, dropped)).filter((model): model is NonNullable<typeof model> => model !== null)
    : probe.models;
  const slashCommands = Array.isArray(probe.slashCommands)
    ? probe.slashCommands.map((cmd) => sanitizeSlashCommand(cmd, dropped)).filter((cmd): cmd is NonNullable<typeof cmd> => cmd !== null)
    : [];
  const skills = Array.isArray(probe.skills)
    ? probe.skills.map((skill) => sanitizeSkill(skill, dropped)).filter((skill): skill is NonNullable<typeof skill> => skill !== null)
    : [];
  const workspaceSnapshots = Array.isArray(entry.workspaceSnapshots)
    ? entry.workspaceSnapshots.map((snap) => sanitizeWorkspaceSnapshot(snap, dropped)).filter((snap): snap is NonNullable<typeof snap> => snap !== null)
    : undefined;

  if (dropped.length > 0) {
    const label = formatInstanceIdForLog(entry.instanceId);
    console.warn(`[goat2] Dropped invalid optional field(s) on provider ${label} (${[...new Set(dropped)].join(", ")})`);
  }

  return decodeServerProvider({
    executionLocation: "local",
    instanceId: entry.instanceId,
    driver: entry.driver,
    ...(displayName !== undefined ? { displayName } : {}),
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
    const instanceId = formatInstanceIdForLog(isRecord(entry) ? entry.instanceId : undefined);
    const field = extractSchemaField(error);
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

/** The host's provider list as v1 ServerProviders; null until the first list arrives. */
export const goat2ProvidersAtom: Atom.Atom<ReadonlyArray<ServerProviderType> | null> = Atom.make(
  (get): ReadonlyArray<ServerProviderType> | null => {
    let unsubscribe = () => {};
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
            get.setSelf<ReadonlyArray<ServerProviderType> | null>(decoded);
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
 *  - v1's cloud defaults (Claude Cloud, Cursor Cloud, Devin Cloud) follow their local sibling (contracts settings.ts
 *    CLOUD_SIBLING_DRIVERS); GOAT 2 runs cloud providers in a later part (PRD part2/providers).
 *  - The ten local kinds with a default instance (ACP registry agents appear only once added) arrive as their drivers
 *    merge into the host.
 */
export const GOAT2_CLOUD_DRIVERS = ["claudeCloud", "cursorCloud", "devinCloud"] as const;
export const GOAT2_LOCAL_DRIVERS: Readonly<Record<string, string>> = {
  codex: "Codex", claudeAgent: "Claude", grok: "Grok", fx: "fx", antigravity: "Antigravity", opencode: "OpenCode",
  cursor: "Cursor", muse: "Muse", pi: "Pi", omo: "OmO",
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
