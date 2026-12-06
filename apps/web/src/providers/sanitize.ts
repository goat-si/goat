// Per-entry sanitization and structural validation for wire ServerProviderEntry lists.
// One malformed entry or blank optional string (e.g. probe.version: "") must never drop the
// remaining providers from the host feed, model picker, sidebar, or Settings > Providers.
import type {
  ProviderOptionDescriptor,
  ServerProviderSkill,
  ServerProviderSlashCommand,
  ServerProviderWorkspaceSnapshot,
} from "@goat2/contracts-rs";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import { safeHttpUrl } from "../lib/safeHttpUrl.ts";

const VALID_PROVIDER_STATES = new Set(["ready", "warning", "error", "disabled"]);
const VALID_AUTH_STATUSES = new Set(["authenticated", "unauthenticated", "unknown"]);
const VALID_CLI_STATES = new Set(["present", "missing", "none"]);

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const trimNonEmpty = (value: unknown): string | undefined => {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
};

const formatInstanceIdForLog = (raw: unknown): string => {
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) return "<unknown>";
  const cleaned = trimmed.replace(/[\u0000-\u001f\u007f]+/g, " ");
  return cleaned.length > 64 ? `${cleaned.slice(0, 64)}…` : cleaned;
};

/**
 * Clean a nullable string field (`string | null`): valid non-blank strings are trimmed; blank
 * strings or unexpected non-null types become `null` and record the field name once.
 */
function sanitizeNullableString(
  raw: unknown,
  field: string,
  dropped: string[],
): string | null {
  if (raw === null || raw === undefined) return null;
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) {
    dropped.push(field);
    return null;
  }
  return trimmed;
}

/**
 * Clean an optional string field (`string | undefined`): valid non-blank strings are trimmed;
 * blank strings or unexpected non-undefined types are dropped and record the field name once.
 */
function sanitizeOptionalString(
  raw: unknown,
  field: string,
  dropped: string[],
): string | undefined {
  if (raw === undefined) return undefined;
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) {
    dropped.push(field);
    return undefined;
  }
  return trimmed;
}

function sanitizeOptionDescriptor(
  raw: unknown,
  dropped: string[],
): ProviderOptionDescriptor | null {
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
  const description = sanitizeOptionalString(
    raw.description,
    "models.capabilities.optionDescriptors.description",
    dropped,
  );
  if (raw.type === "boolean") {
    return {
      type: "boolean",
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
    const choiceDescription = sanitizeOptionalString(
      choice.description,
      "models.capabilities.optionDescriptors.options.description",
      dropped,
    );
    options.push({
      id: choiceId,
      label: choiceLabel,
      ...(choiceDescription !== undefined ? { description: choiceDescription } : {}),
      ...(typeof choice.isDefault === "boolean" ? { isDefault: choice.isDefault } : {}),
    });
  }
  const currentValue = sanitizeOptionalString(
    raw.currentValue,
    "models.capabilities.optionDescriptors.currentValue",
    dropped,
  );
  let promptInjectedValues: string[] | undefined;
  if (Array.isArray(raw.promptInjectedValues)) {
    const cleaned = raw.promptInjectedValues
      .map((value) => trimNonEmpty(value))
      .filter((value): value is string => value !== undefined);
    if (cleaned.length !== raw.promptInjectedValues.length) {
      dropped.push("models.capabilities.optionDescriptors.promptInjectedValues");
    }
    if (cleaned.length > 0) promptInjectedValues = cleaned;
  }
  const role = raw.role === "reasoning" ? "reasoning" : undefined;
  return {
    type: "select",
    id,
    label,
    ...(description !== undefined ? { description } : {}),
    options,
    ...(currentValue !== undefined ? { currentValue } : {}),
    ...(promptInjectedValues !== undefined ? { promptInjectedValues } : {}),
    ...(role !== undefined ? { role } : {}),
  };
}

function sanitizeModel(raw: unknown, dropped: string[]): ServerProviderModel | null {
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
  const name = trimmedName ?? slug;
  if (trimmedName === undefined) {
    dropped.push("models.name");
  }
  const shortName = sanitizeOptionalString(raw.shortName, "models.shortName", dropped);
  const subProvider = sanitizeOptionalString(raw.subProvider, "models.subProvider", dropped);
  let aliases: string[] | undefined;
  if (Array.isArray(raw.aliases)) {
    const cleaned = raw.aliases
      .map((alias) => trimNonEmpty(alias))
      .filter((alias): alias is string => alias !== undefined);
    if (cleaned.length !== raw.aliases.length) {
      dropped.push("models.aliases");
    }
    if (cleaned.length > 0) aliases = cleaned;
  }
  let capabilities: ServerProviderModel["capabilities"] = null;
  if (isRecord(raw.capabilities)) {
    if (Array.isArray(raw.capabilities.optionDescriptors)) {
      const descriptors = raw.capabilities.optionDescriptors
        .map((item) => sanitizeOptionDescriptor(item, dropped))
        .filter((item): item is ProviderOptionDescriptor => item !== null);
      capabilities = { optionDescriptors: descriptors };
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
    ...(typeof raw.supportsTextGeneration === "boolean"
      ? { supportsTextGeneration: raw.supportsTextGeneration }
      : {}),
    capabilities,
  };
}

function sanitizeSlashCommand(
  raw: unknown,
  dropped: string[],
): ServerProviderSlashCommand | null {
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
  let input: ServerProviderSlashCommand["input"];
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

function sanitizeSkill(raw: unknown, dropped: string[]): ServerProviderSkill | null {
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
  const shortDescription = sanitizeOptionalString(
    raw.shortDescription,
    "skills.shortDescription",
    dropped,
  );
  return {
    name,
    path,
    enabled: raw.enabled,
    ...(description !== undefined ? { description } : {}),
    ...(scope !== undefined ? { scope } : {}),
    ...(displayName !== undefined ? { displayName } : {}),
    ...(shortDescription !== undefined ? { shortDescription } : {}),
    ...(typeof raw.userInvocationOnly === "boolean"
      ? { userInvocationOnly: raw.userInvocationOnly }
      : {}),
    ...(typeof raw.userInvocable === "boolean" ? { userInvocable: raw.userInvocable } : {}),
  };
}

function sanitizeWorkspaceSnapshot(
  raw: unknown,
  dropped: string[],
): ServerProviderWorkspaceSnapshot | null {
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
    ? raw.slashCommands
        .map((item) => sanitizeSlashCommand(item, dropped))
        .filter((item): item is ServerProviderSlashCommand => item !== null)
    : [];
  const skills = Array.isArray(raw.skills)
    ? raw.skills
        .map((item) => sanitizeSkill(item, dropped))
        .filter((item): item is ServerProviderSkill => item !== null)
    : [];
  return {
    cwd,
    checkedAt,
    slashCommands,
    ...(typeof raw.slashCommandsPending === "boolean"
      ? { slashCommandsPending: raw.slashCommandsPending }
      : {}),
    skills,
  };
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
  const safeId = formatInstanceIdForLog(instanceId);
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

  const dropped: string[] = [];
  const version = sanitizeNullableString(rawProbe.version, "version", dropped);
  const installedVersion =
    rawProbe.installedVersion === undefined
      ? undefined
      : sanitizeNullableString(rawProbe.installedVersion, "installedVersion", dropped);
  const message = sanitizeOptionalString(rawProbe.message, "message", dropped);
  const binaryPath = sanitizeOptionalString(rawProbe.binaryPath, "binaryPath", dropped);
  const cli =
    rawProbe.cli === undefined
      ? undefined
      : typeof rawProbe.cli === "string" && VALID_CLI_STATES.has(rawProbe.cli)
        ? (rawProbe.cli as ServerProviderEntry["probe"]["cli"])
        : (dropped.push("cli"), undefined);

  const rawAuth = rawProbe.auth;
  const authType = sanitizeOptionalString(rawAuth.type, "auth.type", dropped);
  const authLabel = sanitizeOptionalString(rawAuth.label, "auth.label", dropped);
  const authEmail = sanitizeOptionalString(rawAuth.email, "auth.email", dropped);
  const authProfileId = sanitizeOptionalString(rawAuth.profileId, "auth.profileId", dropped);
  const authWorkspaceId = sanitizeOptionalString(rawAuth.workspaceId, "auth.workspaceId", dropped);
  const authEndpoint = sanitizeOptionalString(rawAuth.endpoint, "auth.endpoint", dropped);
  let authAction: ServerProviderEntry["probe"]["auth"]["action"];
  if (rawAuth.action !== undefined) {
    if (isRecord(rawAuth.action)) {
      const elicitationId = trimNonEmpty(rawAuth.action.elicitationId);
      const url = safeHttpUrl(rawAuth.action.url);
      const actionMessage = trimNonEmpty(rawAuth.action.message);
      if (elicitationId !== undefined && url !== null && actionMessage !== undefined) {
        const createdAt = sanitizeOptionalString(rawAuth.action.createdAt, "auth.action.createdAt", dropped);
        const expiresAt = sanitizeOptionalString(rawAuth.action.expiresAt, "auth.action.expiresAt", dropped);
        authAction = {
          elicitationId,
          url,
          message: actionMessage,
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

  const models = Array.isArray(rawProbe.models)
    ? rawProbe.models
        .map((model) => sanitizeModel(model, dropped))
        .filter((model): model is ServerProviderModel => model !== null)
    : (dropped.push("models"), []);

  const slashCommands =
    rawProbe.slashCommands === undefined
      ? undefined
      : Array.isArray(rawProbe.slashCommands)
        ? rawProbe.slashCommands
            .map((cmd) => sanitizeSlashCommand(cmd, dropped))
            .filter((cmd): cmd is ServerProviderSlashCommand => cmd !== null)
        : (dropped.push("slashCommands"), undefined);

  const skills =
    rawProbe.skills === undefined
      ? undefined
      : Array.isArray(rawProbe.skills)
        ? rawProbe.skills
            .map((skill) => sanitizeSkill(skill, dropped))
            .filter((skill): skill is ServerProviderSkill => skill !== null)
        : (dropped.push("skills"), undefined);

  const displayName = sanitizeOptionalString(raw.displayName, "displayName", dropped);
  const acpAgentId = sanitizeOptionalString(raw.acpAgentId, "acpAgentId", dropped);
  const catalogDigest = sanitizeOptionalString(raw.catalogDigest, "catalogDigest", dropped);

  let setup: ServerProviderEntry["setup"];
  if (raw.setup !== undefined) {
    if (
      isRecord(raw.setup) &&
      typeof raw.setup.canAuthenticate === "boolean" &&
      typeof raw.setup.canInstall === "boolean"
    ) {
      let documentationUrl: string | undefined;
      if (raw.setup.documentationUrl !== undefined) {
        const safeDocUrl = safeHttpUrl(raw.setup.documentationUrl);
        if (safeDocUrl === null) {
          dropped.push("setup.documentationUrl");
        } else {
          documentationUrl = safeDocUrl;
        }
      }
      setup = {
        canAuthenticate: raw.setup.canAuthenticate,
        canInstall: raw.setup.canInstall,
        ...(documentationUrl !== undefined ? { documentationUrl } : {}),
      };
    } else {
      dropped.push("setup");
    }
  }

  const workspaceSnapshots =
    raw.workspaceSnapshots === undefined
      ? undefined
      : Array.isArray(raw.workspaceSnapshots)
        ? raw.workspaceSnapshots
            .map((snapshot) => sanitizeWorkspaceSnapshot(snapshot, dropped))
            .filter((snapshot): snapshot is ServerProviderWorkspaceSnapshot => snapshot !== null)
        : (dropped.push("workspaceSnapshots"), undefined);

  if (dropped.length > 0) {
    const uniqueFields = [...new Set(dropped)].join(", ");
    console.warn(`[goat2] Dropped invalid optional field(s) on provider ${safeId} (${uniqueFields})`);
  }

  const entry = raw as unknown as ServerProviderEntry;
  const {
    displayName: _dn,
    acpAgentId: _aid,
    catalogDigest: _cd,
    setup: _st,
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
    ...(acpAgentId !== undefined ? { acpAgentId } : {}),
    ...(catalogDigest !== undefined ? { catalogDigest } : {}),
    ...(setup !== undefined ? { setup } : {}),
    ...(workspaceSnapshots !== undefined ? { workspaceSnapshots } : {}),
    probe: {
      installed: rawProbe.installed,
      version,
      ...(installedVersion !== undefined ? { installedVersion } : {}),
      ...(cli !== undefined ? { cli } : {}),
      ...(binaryPath !== undefined ? { binaryPath } : {}),
      status: rawProbe.status as ServerProviderEntry["probe"]["status"],
      auth: {
        status: rawAuth.status as ServerProviderEntry["probe"]["auth"]["status"],
        ...(authType !== undefined ? { type: authType } : {}),
        ...(authLabel !== undefined ? { label: authLabel } : {}),
        ...(authEmail !== undefined ? { email: authEmail } : {}),
        ...(authAction !== undefined ? { action: authAction } : {}),
        ...(typeof rawAuth.canLogout === "boolean" ? { canLogout: rawAuth.canLogout } : {}),
        ...(typeof rawAuth.subscriptionSharing === "boolean"
          ? { subscriptionSharing: rawAuth.subscriptionSharing }
          : {}),
        ...(authProfileId !== undefined ? { profileId: authProfileId } : {}),
        ...(authWorkspaceId !== undefined ? { workspaceId: authWorkspaceId } : {}),
        ...(authEndpoint !== undefined ? { endpoint: authEndpoint } : {}),
      },
      models,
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
