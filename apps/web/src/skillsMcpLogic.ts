// Pure validation, draft conversion, and SDK compatibility logic for Settings › Skills & MCP.
import type {
  AgentToolListing,
  BuiltInSkillName,
  McpSecretInput,
  McpServerConfig,
  McpServerInput,
} from "@goat2/contracts-rs";
import { webT, type WebLocale, type WebTranslationKey } from "./i18n/index.ts";

/** Matches crates/goat2-contracts/src/skills_mcp.rs SECRET_REDACTED (six U+2022 bullets). */
export const SECRET_REDACTED = "\u2022\u2022\u2022\u2022\u2022\u2022";

/** Matches crates/goat2-contracts/src/skills_mcp.rs RESERVED_MCP_SERVER_NAME. */
export const RESERVED_MCP_SERVER_NAME = "goat";

/** Matches crates/goat2-contracts/src/skills_mcp.rs RESERVED_MCP_SERVER_NAME_ERROR. */
export const RESERVED_MCP_SERVER_NAME_ERROR = webT(
  "settings.skillsMcp.error.reservedName",
  undefined,
  "en",
);

const MCP_SERVER_NAME_RE = /^[a-z0-9][a-z0-9-]{0,39}$/;
const MCP_ENV_KEY_MAX_LEN = 128;
const ENV_KEY_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;
const HEADER_NAME_RE = /^[A-Za-z0-9-]{1,64}$/;
const LOOPBACK_IPV4_RE = /^127(?:\.\d{1,3}){3}$/;
const RAW_USERINFO_AT_RE = /^[a-z][a-z0-9+.-]*:\/\/[^/?#]*@/i;
// eslint-disable-next-line no-control-regex -- intentionally rejects ASCII/C1 control characters in MCP names and headers
const CONTROL_CHAR_RE = /[\u0000-\u001F\u007F-\u009F]/;

export function hasControlOrOuterWhitespace(value: string): boolean {
  return value.trim() !== value || CONTROL_CHAR_RE.test(value);
}

export const GOAT_MCP_SERVER_SUPPORT: Readonly<
  Record<string, ReadonlyArray<McpServerConfig["transport"]>>
> = {
  codex: ["stdio", "http"],
  claudeAgent: ["stdio", "http"],
  cursor: ["stdio", "http"],
  opencode: ["stdio", "http"],
  muse: ["stdio", "http"],
  pi: ["stdio", "http"],
  omo: ["stdio", "http"],
  grok: ["stdio"],
  antigravity: ["stdio"],
  acpRegistry: ["stdio"],
  fx: ["stdio"],
};

export type McpSdkBadgeId =
  | "codex"
  | "claudeAgent"
  | "cursor"
  | "opencode"
  | "muse"
  | "pi"
  | "omo"
  | "acp";

export interface McpSdkBadge {
  readonly id: McpSdkBadgeId;
  readonly labelKey: WebTranslationKey;
  readonly label: string;
}

const DIRECT_SDK_BADGES: ReadonlyArray<{
  readonly id: Exclude<McpSdkBadgeId, "acp">;
  readonly labelKey: WebTranslationKey;
}> = [
  { id: "codex", labelKey: "settings.skillsMcp.sdk.codex" },
  { id: "claudeAgent", labelKey: "settings.skillsMcp.sdk.agentSdk" },
  { id: "cursor", labelKey: "settings.skillsMcp.sdk.cursor" },
  { id: "opencode", labelKey: "settings.skillsMcp.sdk.opencode" },
  { id: "muse", labelKey: "settings.skillsMcp.sdk.muse" },
  { id: "pi", labelKey: "settings.skillsMcp.sdk.pi" },
  { id: "omo", labelKey: "settings.skillsMcp.sdk.omo" },
];

const ACP_DRIVERS: readonly string[] = ["grok", "antigravity", "acpRegistry", "fx"];

export const AGENT_TOOL_LISTING_LABEL_KEYS: Readonly<Record<AgentToolListing, WebTranslationKey>> = {
  core: "settings.skillsMcp.listing.core",
  full: "settings.skillsMcp.listing.full",
  core_eval: "settings.skillsMcp.listing.core_eval",
};

export function agentToolListingLabel(listing: AgentToolListing, locale?: WebLocale): string {
  return webT(AGENT_TOOL_LISTING_LABEL_KEYS[listing], undefined, locale);
}

export const AGENT_TOOL_LISTING_LABELS: Readonly<Record<AgentToolListing, string>> = {
  core: webT("settings.skillsMcp.listing.core", undefined, "en"),
  full: webT("settings.skillsMcp.listing.full", undefined, "en"),
  core_eval: webT("settings.skillsMcp.listing.core_eval", undefined, "en"),
};

export interface BuiltInSkillMeta {
  readonly name: BuiltInSkillName;
  readonly labelKey: WebTranslationKey;
  readonly descriptionKey: WebTranslationKey;
  readonly label: string;
  readonly description: string;
}

const BUILTIN_SKILL_DEFS: ReadonlyArray<{
  readonly name: BuiltInSkillName;
  readonly labelKey: WebTranslationKey;
  readonly descriptionKey: WebTranslationKey;
}> = [
  {
    name: "goat-discipline",
    labelKey: "settings.skillsMcp.builtin.goatDiscipline.label",
    descriptionKey: "settings.skillsMcp.builtin.goatDiscipline.description",
  },
  {
    name: "goat-docs",
    labelKey: "settings.skillsMcp.builtin.goatDocs.label",
    descriptionKey: "settings.skillsMcp.builtin.goatDocs.description",
  },
  {
    name: "computer-use",
    labelKey: "settings.skillsMcp.builtin.computerUse.label",
    descriptionKey: "settings.skillsMcp.builtin.computerUse.description",
  },
  {
    name: "browser",
    labelKey: "settings.skillsMcp.builtin.browser.label",
    descriptionKey: "settings.skillsMcp.builtin.browser.description",
  },
  {
    name: "screen-code",
    labelKey: "settings.skillsMcp.builtin.screenCode.label",
    descriptionKey: "settings.skillsMcp.builtin.screenCode.description",
  },
];

export function getBuiltInSkillItems(locale?: WebLocale): ReadonlyArray<BuiltInSkillMeta> {
  return BUILTIN_SKILL_DEFS.map((def) => ({
    ...def,
    label: webT(def.labelKey, undefined, locale),
    description: webT(def.descriptionKey, undefined, locale),
  }));
}

export const BUILTIN_SKILL_ITEMS: ReadonlyArray<BuiltInSkillMeta> = getBuiltInSkillItems("en");

export function goatMcpProviderName(name: string): string {
  return `${name}_goat`;
}

export function isReservedMcpServerName(name: string): boolean {
  return name.toLowerCase() === RESERVED_MCP_SERVER_NAME;
}

export function isValidMcpServerName(name: string): boolean {
  return MCP_SERVER_NAME_RE.test(name);
}

export function validateMcpServerName(name: string, locale?: WebLocale): string | null {
  if (isReservedMcpServerName(name)) {
    return webT("settings.skillsMcp.error.reservedName", undefined, locale);
  }
  if (!isValidMcpServerName(name)) {
    return webT("settings.skillsMcp.error.invalidName", undefined, locale);
  }
  return null;
}

export function isValidEnvKey(key: string): boolean {
  return key.length <= MCP_ENV_KEY_MAX_LEN && ENV_KEY_RE.test(key);
}

export function isValidHeaderName(name: string): boolean {
  return HEADER_NAME_RE.test(name);
}

export function isValidMcpServerUrl(raw: string): boolean {
  if (hasControlOrOuterWhitespace(raw)) return false;
  try {
    const parsed = new URL(raw);
    const loopback =
      parsed.hostname === "localhost" ||
      parsed.hostname === "[::1]" ||
      (LOOPBACK_IPV4_RE.test(parsed.hostname) &&
        parsed.hostname.split(".").every((octet) => Number(octet) <= 255));
    const normalized = raw.trim().replace(/[\t\n\r]/g, "").replaceAll("\\", "/");
    return (
      (parsed.protocol === "https:" || (parsed.protocol === "http:" && loopback)) &&
      !RAW_USERINFO_AT_RE.test(normalized) &&
      !parsed.username &&
      !parsed.password &&
      !raw.includes("?") &&
      !raw.includes("#")
    );
  } catch {
    return false;
  }
}

export function safeUrlOrigin(raw: string): string {
  try {
    return new URL(raw).origin;
  } catch {
    return raw;
  }
}

export function supportedSdkBadges(
  transport: McpServerConfig["transport"],
  locale?: WebLocale,
): ReadonlyArray<McpSdkBadge> {
  const badges: McpSdkBadge[] = [];
  for (const entry of DIRECT_SDK_BADGES) {
    if (GOAT_MCP_SERVER_SUPPORT[entry.id]?.includes(transport)) {
      badges.push({
        id: entry.id,
        labelKey: entry.labelKey,
        label: webT(entry.labelKey, undefined, locale),
      });
    }
  }
  if (ACP_DRIVERS.some((driver) => GOAT_MCP_SERVER_SUPPORT[driver]?.includes(transport))) {
    const labelKey: WebTranslationKey = "settings.skillsMcp.sdk.acp";
    badges.push({
      id: "acp",
      labelKey,
      label: webT(labelKey, undefined, locale),
    });
  }
  return badges;
}

export function supportedProviders(
  transport: McpServerConfig["transport"],
  locale?: WebLocale,
): string {
  return supportedSdkBadges(transport, locale)
    .map((badge) => badge.label)
    .join(", ");
}

export interface McpDraftEntry {
  readonly id: string;
  readonly key: string;
  readonly value: string;
  /** True when the entry originated from an existing stored slot on the server being edited. */
  readonly existing: boolean;
}

export interface McpDraft {
  readonly name: string;
  readonly transport: "stdio" | "http";
  readonly command: string;
  readonly args: string;
  readonly url: string;
  readonly entries: ReadonlyArray<McpDraftEntry>;
  readonly enabled: boolean;
}

export function draftFor(name = "", config?: McpServerConfig): McpDraft {
  const slots = config
    ? config.transport === "stdio"
      ? config.env
      : config.headers
    : {};
  return {
    name,
    transport: config?.transport ?? "stdio",
    enabled: config?.enabled ?? true,
    command: config?.transport === "stdio" ? config.command : "",
    args: config?.transport === "stdio" ? config.args.join("\n") : "",
    url: config?.transport === "http" ? config.url : "",
    entries: Object.entries(slots).map(([key, slot]) => ({
      id: key,
      key,
      value: slot?.hasValue ? SECRET_REDACTED : "",
      existing: Boolean(slot?.hasValue),
    })),
  };
}

export function inputFromDraft(
  draft: McpDraft,
  existingNames: ReadonlySet<string>,
  originalName?: string,
  locale?: WebLocale,
): { readonly name: string; readonly server: McpServerInput } | { readonly error: string } {
  const nameError = validateMcpServerName(draft.name, locale);
  if (nameError) return { error: nameError };

  if (draft.name !== originalName && existingNames.has(draft.name)) {
    return { error: webT("settings.skillsMcp.error.duplicateName", undefined, locale) };
  }

  const keys = draft.entries.map(({ key }) => draft.transport === "http" ? key.toLowerCase() : key);
  if (new Set(keys).size !== keys.length) {
    return { error: webT("settings.skillsMcp.error.duplicateKey", undefined, locale) };
  }

  const secretRecord: Record<string, McpSecretInput> = {};
  for (const entry of draft.entries) {
    const validKey =
      draft.transport === "stdio" ? isValidEnvKey(entry.key) : isValidHeaderName(entry.key);
    if (!validKey) {
      return {
        error:
          draft.transport === "stdio"
            ? webT("settings.skillsMcp.error.invalidEnvKey", undefined, locale)
            : webT("settings.skillsMcp.error.invalidHeaderName", undefined, locale),
      };
    }
    if (entry.value === SECRET_REDACTED) {
      if (!entry.existing) {
        return {
          error: webT(
            "settings.skillsMcp.error.missingSecretValue",
            { key: entry.key },
            locale,
          ),
        };
      }
      secretRecord[entry.key] = { kind: "keep" };
    } else {
      secretRecord[entry.key] = { kind: "value", value: entry.value };
    }
  }

  if (draft.transport === "stdio") {
    if (!draft.command.trim() || hasControlOrOuterWhitespace(draft.command)) {
      return {
        error: webT("settings.skillsMcp.error.invalidCommand", undefined, locale),
      };
    }
    return {
      name: draft.name,
      server: {
        transport: "stdio",
        enabled: draft.enabled,
        command: draft.command,
        args: draft.args === "" ? [] : draft.args.split("\n"),
        env: secretRecord,
      },
    };
  }

  if (!isValidMcpServerUrl(draft.url)) {
    return {
      error: webT("settings.skillsMcp.error.invalidUrl", undefined, locale),
    };
  }
  return {
    name: draft.name,
    server: {
      transport: "http",
      enabled: draft.enabled,
      url: draft.url,
      headers: secretRecord,
    },
  };
}

/** Converts an existing persisted McpServerConfig into an UpsertMcpServer input that toggles `enabled` while keeping all stored secrets. */
export function toggleConfigToInput(config: McpServerConfig, enabled: boolean): McpServerInput {
  if (config.transport === "stdio") {
    const env: Record<string, McpSecretInput> = {};
    for (const key of Object.keys(config.env)) {
      env[key] = { kind: "keep" };
    }
    return {
      transport: "stdio",
      enabled,
      command: config.command,
      args: [...config.args],
      env,
    };
  }
  const headers: Record<string, McpSecretInput> = {};
  for (const key of Object.keys(config.headers)) {
    headers[key] = { kind: "keep" };
  }
  return {
    transport: "http",
    enabled,
    url: config.url,
    headers,
  };
}

/** What a person on another machine changed in an MCP server they see there: on/off and dropped keys only. null when
 * they changed anything else (a new server, transport, command, arguments, URL, a new key or a secret value): those are
 * entered on that machine itself, as they can hold credentials (patch_mcp_server, R2 remote parity S2). */
export function mcpPatchFor(
  shown: McpServerConfig | undefined,
  input: McpServerInput,
): { readonly enabled: boolean; readonly removeKeys: ReadonlyArray<string> } | null {
  if (!shown || shown.transport !== input.transport) return null;
  const shownKeys = Object.keys(shown.transport === "stdio" ? shown.env : shown.headers);
  const inputKeys = input.transport === "stdio" ? input.env : input.headers;
  if (shown.transport === "stdio" && input.transport === "stdio") {
    const sameArgs = shown.args.length === input.args.length && shown.args.every((arg, i) => arg === input.args[i]);
    if (shown.command !== input.command || !sameArgs) return null;
  } else if (shown.transport === "http" && input.transport === "http" && shown.url !== input.url) {
    return null;
  }
  for (const [key, value] of Object.entries(inputKeys)) {
    if (!shownKeys.includes(key) || value.kind !== "keep") return null;
  }
  return { enabled: input.enabled ?? true, removeKeys: shownKeys.filter((key) => !(key in inputKeys)) };
}

/** The shown config after a patch the target accepted (the settings feed confirms it). */
export function applyMcpPatch(
  shown: McpServerConfig,
  patch: { readonly enabled: boolean; readonly removeKeys: ReadonlyArray<string> },
): McpServerConfig {
  const drop = <T,>(slots: Record<string, T>) =>
    Object.fromEntries(Object.entries(slots).filter(([key]) => !patch.removeKeys.includes(key)));
  return shown.transport === "stdio"
    ? { ...shown, enabled: patch.enabled, env: drop(shown.env) }
    : { ...shown, enabled: patch.enabled, headers: drop(shown.headers) };
}
