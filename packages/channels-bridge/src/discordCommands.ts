import type { AuthRuntime } from "./auth.ts";
import type { Env } from "./types.ts";

/**
 * Least-privilege Managed Discord bot permissions:
 * ADD_REACTIONS (1<<6 = 64) | VIEW_CHANNEL (1<<10 = 1024) | SEND_MESSAGES (1<<11 = 2048) |
 * READ_MESSAGE_HISTORY (1<<16 = 65536) | SEND_MESSAGES_IN_THREADS (1<<38 = 274877906944).
 */
export const DISCORD_MANAGED_BOT_PERMISSIONS = (
  (1n << 6n) |
  (1n << 10n) |
  (1n << 11n) |
  (1n << 16n) |
  (1n << 38n)
).toString();

export interface DiscordSlashCommandOption {
  readonly type: number;
  readonly name: string;
  readonly description: string;
  readonly required?: boolean;
}

export interface DiscordSlashCommandDef {
  readonly name: string;
  readonly description: string;
  readonly type: 1;
  readonly options: readonly DiscordSlashCommandOption[];
}

export interface DiscordGlobalSlashCommandDef extends DiscordSlashCommandDef {
  readonly integration_types: readonly number[];
  readonly contexts: readonly number[];
}

/**
 * Guild-scoped Managed Discord slash commands (context 0: GUILD).
 * Registered per guild on OAuth install for instant 0-second availability without global-only fields.
 */
export const MANAGED_DISCORD_GUILD_COMMANDS: readonly DiscordSlashCommandDef[] = [
  {
    name: "goat",
    description: "Ask GOAT a question or assign a task",
    type: 1,
    options: [
      {
        type: 3,
        name: "prompt",
        description: "Message or task for GOAT",
        required: true,
      },
      {
        type: 11,
        name: "attachment",
        description: "Optional file attachment",
        required: false,
      },
    ],
  },
  {
    name: "new",
    description: "Start a fresh GOAT conversation",
    type: 1,
    options: [
      {
        type: 3,
        name: "prompt",
        description: "First message for the new GOAT conversation",
        required: true,
      },
      {
        type: 11,
        name: "attachment",
        description: "Optional file attachment",
        required: false,
      },
    ],
  },
  {
    name: "link",
    description: "Link your Discord account to GOAT with a one-time code",
    type: 1,
    options: [
      {
        type: 3,
        name: "code",
        description: "One-time link code from GOAT Settings > Channels > Discord",
        required: true,
      },
    ],
  },
];

/**
 * Global Managed Discord slash commands restricted strictly to BOT_DM (context 1) so they never
 * duplicate per-guild commands (context 0) and never expose private GOAT replies in Group DMs (context 2).
 */
export const MANAGED_DISCORD_GLOBAL_COMMANDS: readonly DiscordGlobalSlashCommandDef[] =
  MANAGED_DISCORD_GUILD_COMMANDS.map((cmd) => ({
    ...cmd,
    integration_types: [0],
    contexts: [1],
  }));

export interface DiscordCommandRegistrationResult {
  readonly ok: boolean;
  readonly status?: number;
}

const COMMAND_REGISTRATION_TIMEOUT_MS = 4_000;

function timeoutSignal(): AbortSignal | undefined {
  return typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function"
    ? AbortSignal.timeout(COMMAND_REGISTRATION_TIMEOUT_MS)
    : undefined;
}

/** Best-effort guild-scoped command registration on OAuth install (instant 0-second availability). */
export async function registerDiscordGuildCommands(
  env: Env,
  runtime: Pick<AuthRuntime, "fetch">,
  guildId: string,
): Promise<DiscordCommandRegistrationResult> {
  const clientId = env.DISCORD_CLIENT_ID?.trim() ?? "";
  const botToken = env.DISCORD_BOT_TOKEN?.trim() ?? "";
  const cleanGuildId = guildId.trim();
  if (clientId.length === 0 || botToken.length === 0 || cleanGuildId.length === 0) {
    return { ok: false };
  }
  try {
    const signal = timeoutSignal();
    const resp = await runtime.fetch(
      `https://discord.com/api/v10/applications/${encodeURIComponent(clientId)}/guilds/${encodeURIComponent(cleanGuildId)}/commands`,
      {
        method: "PUT",
        headers: {
          authorization: `Bot ${botToken}`,
          "content-type": "application/json",
        },
        body: JSON.stringify(MANAGED_DISCORD_GUILD_COMMANDS),
        ...(signal !== undefined ? { signal } : {}),
      },
    );
    return { ok: resp.ok, status: resp.status };
  } catch {
    return { ok: false };
  }
}

/** Global BOT_DM command registration helper (used by deploy scripts / ops tooling). */
export async function registerDiscordGlobalCommands(
  env: Env,
  runtime: Pick<AuthRuntime, "fetch">,
): Promise<DiscordCommandRegistrationResult> {
  const clientId = env.DISCORD_CLIENT_ID?.trim() ?? "";
  const botToken = env.DISCORD_BOT_TOKEN?.trim() ?? "";
  if (clientId.length === 0 || botToken.length === 0) {
    return { ok: false };
  }
  try {
    const signal = timeoutSignal();
    const resp = await runtime.fetch(
      `https://discord.com/api/v10/applications/${encodeURIComponent(clientId)}/commands`,
      {
        method: "PUT",
        headers: {
          authorization: `Bot ${botToken}`,
          "content-type": "application/json",
        },
        body: JSON.stringify(MANAGED_DISCORD_GLOBAL_COMMANDS),
        ...(signal !== undefined ? { signal } : {}),
      },
    );
    return { ok: resp.ok, status: resp.status };
  } catch {
    return { ok: false };
  }
}
