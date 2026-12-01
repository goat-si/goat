// GOAT 2 seam: pure validation & draft logic for Settings › Skills & MCP (W4-3 Slice 1).
// Adapted from GOAT v1 @916b5ccc1b2:
// - packages/contracts/src/mcpServers.ts
// - packages/contracts/src/builtinSkills.ts
// - packages/contracts/src/agentSurface/listing.ts
// - apps/web/src/components/settings/McpServersSettings.logic.ts
import type {
  AgentToolListing,
  BuiltInSkillName,
  McpSecretInput,
  McpServerConfig,
  McpServerInput,
} from "@goat2/contracts-rs";

/** Matches crates/goat2-contracts/src/skills_mcp.rs SECRET_REDACTED (six U+2022 bullets). */
export const SECRET_REDACTED = "\u2022\u2022\u2022\u2022\u2022\u2022";

/** Matches crates/goat2-contracts/src/skills_mcp.rs RESERVED_MCP_SERVER_NAME. */
export const RESERVED_MCP_SERVER_NAME = "goat";

/** Matches crates/goat2-contracts/src/skills_mcp.rs RESERVED_MCP_SERVER_NAME_ERROR. */
export const RESERVED_MCP_SERVER_NAME_ERROR =
  "The name 'goat' is reserved for GOAT's built-in MCP server.";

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
  grok: ["stdio"],
  antigravity: ["stdio"],
  acpRegistry: ["stdio"],
  fx: ["stdio"],
};

export const AGENT_TOOL_LISTING_LABELS: Readonly<Record<AgentToolListing, string>> = {
  core: "Core",
  full: "All tools",
  core_eval: "Core + goat_eval",
};

export interface BuiltInSkillMeta {
  readonly name: BuiltInSkillName;
  readonly label: string;
  readonly description: string;
}

/** Matches GOAT v1 packages/contracts/src/builtinSkills.ts BUILTIN_SKILLS. */
export const BUILTIN_SKILL_ITEMS: ReadonlyArray<BuiltInSkillMeta> = [
  {
    name: "goat-discipline",
    label: "Development discipline",
    description:
      "Built in. On a turn whose message names $goat-discipline, agents get GOAT's longer guidance for code changes. Off keeps it out of the $ menu and out of turns.",
  },
  {
    name: "goat-docs",
    label: "GOAT Docs",
    description:
      "Built in. On a turn whose message names $goat-docs, agents answer questions about GOAT from its user guides and cite them. Off keeps it out of the $ menu and out of turns.",
  },
  {
    name: "computer-use",
    label: "Computer Use",
    description:
      "Built in. Operate app windows on the computer that runs GOAT: observe, act, and verify at checkpoints. Loads on turns with computer use attached.",
  },
  {
    name: "browser",
    label: "Browser",
    description:
      "Built in. Read and operate web pages in GOAT's browser: observe, act, and verify. Loads on turns with the browser attached.",
  },
  {
    name: "screen-code",
    label: "Screen Code",
    description:
      "Built in. Run bounded JavaScript cells against available GOAT browser tabs or admitted desktop apps. Loads when either surface is attached.",
  },
];

export function goatMcpProviderName(name: string): string {
  return `${name}_goat`;
}

export function isReservedMcpServerName(name: string): boolean {
  return name.toLowerCase() === RESERVED_MCP_SERVER_NAME;
}

export function isValidMcpServerName(name: string): boolean {
  return MCP_SERVER_NAME_RE.test(name);
}

export function validateMcpServerName(name: string): string | null {
  if (isReservedMcpServerName(name)) {
    return RESERVED_MCP_SERVER_NAME_ERROR;
  }
  if (!isValidMcpServerName(name)) {
    return "Name must start with a lowercase letter or number and contain at most 40 lowercase letters, numbers, or hyphens.";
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

export function supportedProviders(transport: McpServerConfig["transport"]): string {
  const names = [
    ["codex", "Codex"],
    ["claudeAgent", "Claude"],
    ["cursor", "Cursor"],
  ] as const;
  const labels: string[] = names
    .filter(([driver]) => GOAT_MCP_SERVER_SUPPORT[driver]?.includes(transport))
    .map(([, label]) => label);
  if (
    ["grok", "antigravity", "acpRegistry", "fx"].some((driver) =>
      GOAT_MCP_SERVER_SUPPORT[driver]?.includes(transport),
    )
  ) {
    labels.push("ACP agents");
  }
  return labels.join(", ");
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
): { readonly name: string; readonly server: McpServerInput } | { readonly error: string } {
  const nameError = validateMcpServerName(draft.name);
  if (nameError) return { error: nameError };

  if (draft.name !== originalName && existingNames.has(draft.name)) {
    return { error: "A server with this name already exists." };
  }

  const keys = draft.entries.map(({ key }) => key);
  if (new Set(keys).size !== keys.length) {
    return { error: "Each key must be unique." };
  }

  const secretRecord: Record<string, McpSecretInput> = {};
  for (const entry of draft.entries) {
    const validKey =
      draft.transport === "stdio" ? isValidEnvKey(entry.key) : isValidHeaderName(entry.key);
    if (!validKey) {
      return {
        error:
          draft.transport === "stdio"
            ? "Environment variable names must start with a letter or underscore and use letters, numbers, or underscores."
            : "HTTP header names must be 1 to 64 letters, numbers, or hyphens.",
      };
    }
    if (entry.value === SECRET_REDACTED) {
      if (!entry.existing) {
        return { error: `Enter a value for new key '${entry.key}'.` };
      }
      secretRecord[entry.key] = { kind: "keep" };
    } else {
      secretRecord[entry.key] = { kind: "value", value: entry.value };
    }
  }

  if (draft.transport === "stdio") {
    if (!draft.command.trim() || hasControlOrOuterWhitespace(draft.command)) {
      return {
        error:
          "Command must not be empty, have surrounding whitespace, or contain control characters.",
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
      error:
        "URL must use HTTPS or loopback HTTP (localhost, 127.x.y.z, [::1]), without credentials, query, or fragment.",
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
