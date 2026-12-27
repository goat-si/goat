// Per-entry sanitization and structural validation for wire ServerProviderEntry lists.
// One malformed entry or blank optional string (e.g. probe.version: "") must never drop the
// remaining providers from the host feed, model picker, sidebar, or Settings > Providers.
// The field helpers are shared with the v1 seam and the phone (@goat2/client providerSanitize.ts).
import {
  droppedProviderFieldsWarning,
  formatProviderInstanceIdForLog,
  isProviderRecord as isRecord,
  sanitizeCatalogFreshness,
  sanitizeNullableString,
  sanitizeOptionalString,
  sanitizeProviderAuthFields,
  sanitizeProviderCapabilityManifest,
  sanitizeProviderCli,
  sanitizeProviderList,
  sanitizeProviderModel,
  sanitizeProviderModelSource,
  sanitizeProviderSetup,
  sanitizeProviderSkill,
  sanitizeProviderSlashCommand,
  sanitizeProviderWorkspaceSnapshot,
  trimNonEmpty,
  type DroppedProviderFields,
} from "@goat2/client";
import type { ServerProviderEntry } from "./wire.ts";

const VALID_PROVIDER_STATES = new Set(["ready", "warning", "error", "disabled"]);
const VALID_AUTH_STATUSES = new Set(["authenticated", "unauthenticated", "unknown"]);

/** An optional list field: undefined stays undefined, a non-list is dropped and recorded. */
function optionalList<T>(
  raw: unknown,
  field: string,
  sanitize: (item: unknown, dropped: DroppedProviderFields) => T | null,
  dropped: DroppedProviderFields,
): T[] | undefined {
  if (raw === undefined) return undefined;
  if (!Array.isArray(raw)) {
    dropped.push(field);
    return undefined;
  }
  return sanitizeProviderList(raw, sanitize, dropped);
}

/**
 * Validate and sanitize one wire `ServerProviderEntry`.
 * - Missing/corrupt required structure (`instanceId`, `driver`, `probe`, `probe.status`, `probe.auth`,
 *   `probe.checkedAt`) skips ONLY this entry with one `console.warn` naming `instanceId` + field.
 * - Bad optional/nullable fields (such as `probe.version: ""`) are dropped/nulled with one
 *   `console.warn` naming `instanceId` + field(s) so the entry and all siblings still render.
 */
export function sanitizeProviderEntry(raw: unknown): ServerProviderEntry | null {
  if (!isRecord(raw)) {
    console.warn("[goat2] Skipping malformed provider entry (<unknown>.entry): expected object");
    return null;
  }
  const instanceId = trimNonEmpty(raw.instanceId);
  if (instanceId === undefined) {
    console.warn("[goat2] Skipping malformed provider entry (<unknown>.instanceId): expected non-blank string");
    return null;
  }
  const safeId = formatProviderInstanceIdForLog(instanceId);
  const driver = trimNonEmpty(raw.driver);
  if (driver === undefined) {
    console.warn(`[goat2] Skipping malformed provider entry (${safeId}.driver): expected non-blank string`);
    return null;
  }
  if (typeof raw.enabled !== "boolean") {
    console.warn(`[goat2] Skipping malformed provider entry (${safeId}.enabled): expected boolean`);
    return null;
  }
  if (!isRecord(raw.probe)) {
    console.warn(`[goat2] Skipping malformed provider entry (${safeId}.probe): expected object`);
    return null;
  }
  const rawProbe = raw.probe;
  if (typeof rawProbe.installed !== "boolean") {
    console.warn(`[goat2] Skipping malformed provider entry (${safeId}.probe.installed): expected boolean`);
    return null;
  }
  if (typeof rawProbe.status !== "string" || !VALID_PROVIDER_STATES.has(rawProbe.status)) {
    console.warn(`[goat2] Skipping malformed provider entry (${safeId}.probe.status): invalid status`);
    return null;
  }
  if (!isRecord(rawProbe.auth) || typeof rawProbe.auth.status !== "string" || !VALID_AUTH_STATUSES.has(rawProbe.auth.status)) {
    console.warn(`[goat2] Skipping malformed provider entry (${safeId}.probe.auth): invalid auth`);
    return null;
  }
  const checkedAt = trimNonEmpty(rawProbe.checkedAt);
  if (checkedAt === undefined) {
    console.warn(`[goat2] Skipping malformed provider entry (${safeId}.probe.checkedAt): expected timestamp`);
    return null;
  }

  const dropped: DroppedProviderFields = [];
  const version = sanitizeNullableString(rawProbe.version, "version", dropped);
  const installedVersion =
    rawProbe.installedVersion === undefined
      ? undefined
      : sanitizeNullableString(rawProbe.installedVersion, "installedVersion", dropped);
  const message = sanitizeOptionalString(rawProbe.message, "message", dropped);
  const binaryPath = sanitizeOptionalString(rawProbe.binaryPath, "binaryPath", dropped);
  const cli = sanitizeProviderCli(rawProbe.cli, dropped);
  const auth = {
    status: rawProbe.auth.status as ServerProviderEntry["probe"]["auth"]["status"],
    ...sanitizeProviderAuthFields(rawProbe.auth, dropped),
  };
  const models = Array.isArray(rawProbe.models)
    ? sanitizeProviderList(rawProbe.models, sanitizeProviderModel, dropped)
    : (dropped.push("models"), []);
  const providerSources = optionalList(
    rawProbe.providerSources,
    "providerSources",
    sanitizeProviderModelSource,
    dropped,
  );
  const slashCommands = optionalList(rawProbe.slashCommands, "slashCommands", sanitizeProviderSlashCommand, dropped);
  const skills = optionalList(rawProbe.skills, "skills", sanitizeProviderSkill, dropped);
  const catalogFreshness = sanitizeCatalogFreshness(rawProbe.catalogFreshness, dropped);
  const catalogFetchedAt = sanitizeOptionalString(rawProbe.catalogFetchedAt, "catalogFetchedAt", dropped);
  const displayName = sanitizeOptionalString(raw.displayName, "displayName", dropped);
  const accountName = sanitizeOptionalString(raw.accountName, "accountName", dropped);
  const acpAgentId = sanitizeOptionalString(raw.acpAgentId, "acpAgentId", dropped);
  const catalogDigest = sanitizeOptionalString(raw.catalogDigest, "catalogDigest", dropped);
  const setup = sanitizeProviderSetup(raw.setup, dropped);
  const capabilityManifest = sanitizeProviderCapabilityManifest(raw.capabilityManifest, dropped);
  const workspaceSnapshots = optionalList(
    raw.workspaceSnapshots,
    "workspaceSnapshots",
    sanitizeProviderWorkspaceSnapshot,
    dropped,
  );

  const warning = droppedProviderFieldsWarning(instanceId, dropped);
  if (warning !== null) console.warn(warning);

  const entry = raw as unknown as ServerProviderEntry;
  const {
    displayName: _dn,
    accountName: _an,
    acpAgentId: _aid,
    catalogDigest: _cd,
    setup: _st,
    capabilityManifest: _cm,
    workspaceSnapshots: _ws,
    probe: _pr,
    ...restEntry
  } = entry;

  return {
    ...restEntry,
    instanceId,
    driver,
    enabled: raw.enabled,
    ...(displayName !== undefined ? { displayName } : {}),
    ...(accountName !== undefined ? { accountName } : {}),
    ...(acpAgentId !== undefined ? { acpAgentId } : {}),
    ...(catalogDigest !== undefined ? { catalogDigest } : {}),
    ...(setup !== undefined ? { setup } : {}),
    ...(capabilityManifest !== undefined ? { capabilityManifest } : {}),
    ...(workspaceSnapshots !== undefined ? { workspaceSnapshots } : {}),
    probe: {
      installed: rawProbe.installed,
      version,
      ...(installedVersion !== undefined ? { installedVersion } : {}),
      ...(cli !== undefined ? { cli } : {}),
      ...(binaryPath !== undefined ? { binaryPath } : {}),
      status: rawProbe.status as ServerProviderEntry["probe"]["status"],
      auth,
      models,
      ...(providerSources !== undefined ? { providerSources } : {}),
      ...(catalogFreshness !== undefined ? { catalogFreshness } : {}),
      ...(catalogFetchedAt !== undefined ? { catalogFetchedAt } : {}),
      ...(slashCommands !== undefined ? { slashCommands } : {}),
      ...(skills !== undefined ? { skills } : {}),
      checkedAt,
      ...(message !== undefined ? { message } : {}),
    },
  };
}

/** Validate and sanitize every entry of a `providers` frame individually. */
export function sanitizeProviderEntries(raw: unknown): ServerProviderEntry[] {
  if (!Array.isArray(raw)) {
    console.warn("[goat2] Ignoring malformed providers frame (providers): expected array");
    return [];
  }
  const out: ServerProviderEntry[] = [];
  for (const item of raw) {
    const sanitized = sanitizeProviderEntry(item);
    if (sanitized !== null) out.push(sanitized);
  }
  return out;
}
