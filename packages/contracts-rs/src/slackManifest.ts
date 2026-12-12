// Slack app manifest for a self-hosted GOAT Slack app (Settings > Channels > Slack, web and mobile), plus the token
// helpers the setup screens share. Slack's Agent messaging experience lives at features.agent_view.agent_description;
// the legacy features.assistant_view is never written, and an app never carries both (Slack changelog 2026-06-30).
// The Create link is Slack's documented https://api.slack.com/apps?new_app=1&manifest_yaml=<encodeURIComponent(yaml)>,
// encoded once; Copy YAML / Copy JSON cover a link Slack does not prefill.

export type SlackManifestPreset = "recommended" | "minimal";

export const SLACK_MANIFEST_PRESETS: readonly SlackManifestPreset[] = ["recommended", "minimal"];
export const DEFAULT_SLACK_MANIFEST_PRESET: SlackManifestPreset = "recommended";
export const DEFAULT_SLACK_APP_NAME = "GOAT 2";
/** Slack's limit for display_information.name. */
export const SLACK_APP_NAME_MAX_LENGTH = 35;
export const SLACK_AGENT_DESCRIPTION = "Work with your local GOAT agent from Slack.";
export const SLACK_CREATE_APP_BASE_URL = "https://api.slack.com/apps?new_app=1&manifest_yaml=";
/** Longer links may be cut by a browser or proxy before Slack reads them; the copy buttons stay beside the link. */
export const SLACK_MANIFEST_URL_SAFE_LENGTH = 8_000;

const MINIMAL_BOT_SCOPES = ["chat:write", "assistant:write", "im:history", "app_mentions:read"] as const;
const RECOMMENDED_BOT_SCOPES = [
  ...MINIMAL_BOT_SCOPES,
  "channels:history",
  "groups:history",
  "channels:read",
  "groups:read",
  "reactions:write",
  "files:read",
  "files:write",
  "chat:write.customize",
  "users:read",
  "users:read.email",
  "team:read",
  "im:read",
  "im:write",
  "mpim:read",
  "mpim:history",
  "chat:write.public",
  "channels:join",
] as const;
const MINIMAL_BOT_EVENTS = [
  "app_home_opened",
  "message.im",
  "app_mention",
  "app_context_changed",
  "agent_session_stopped",
  "agent_session_title_changed",
] as const;
const RECOMMENDED_BOT_EVENTS = [...MINIMAL_BOT_EVENTS, "message.channels", "message.groups"] as const;

/** The Slack tool opt-ins the manifest asks scopes for (Settings > Channels > Slack > Agent tools). */
export interface SlackManifestToolOptIns {
  /** Member lookup: users:read, and users:read.email for lookup by email. */
  readonly members?: boolean;
  /** Channel history of allowlisted channels: channels:history, groups:history. */
  readonly history?: boolean;
  /** Search with the owner's user token: the user scope search:read. */
  readonly search?: boolean;
}

/** The scopes each opt-in adds; the connected tools (reply, thread read, reactions, upload) use the preset's. */
export const SLACK_TOOL_OPT_IN_SCOPES = {
  members: { bot: ["users:read", "users:read.email"], user: [] },
  history: { bot: ["channels:history", "groups:history"], user: [] },
  search: { bot: [], user: ["search:read"] },
} as const satisfies Record<keyof SlackManifestToolOptIns, { readonly bot: readonly string[]; readonly user: readonly string[] }>;

/** Bot and user scopes the opt-ins add, in a stable order. */
export function slackToolOptInScopes(optIns: SlackManifestToolOptIns | null | undefined): {
  readonly bot: readonly string[];
  readonly user: readonly string[];
} {
  const bot: string[] = [];
  const user: string[] = [];
  for (const key of ["members", "history", "search"] as const) {
    if (optIns?.[key] !== true) continue;
    bot.push(...SLACK_TOOL_OPT_IN_SCOPES[key].bot);
    user.push(...SLACK_TOOL_OPT_IN_SCOPES[key].user);
  }
  return { bot, user };
}

export interface SlackAppManifest {
  readonly display_information: { readonly name: string };
  readonly features: {
    readonly app_home: {
      readonly messages_tab_enabled: boolean;
      readonly messages_tab_read_only_enabled: boolean;
    };
    readonly bot_user: { readonly display_name: string };
    readonly agent_view: { readonly agent_description: string };
  };
  /** `user` only when an opt-in needs a user token (search). */
  readonly oauth_config: { readonly scopes: { readonly bot: readonly string[]; readonly user?: readonly string[] } };
  readonly settings: {
    readonly event_subscriptions: { readonly bot_events: readonly string[] };
    readonly interactivity: { readonly is_enabled: boolean };
    readonly socket_mode_enabled: boolean;
    /** Rotating tokens (xoxe-) expire; the host keeps one long-lived xoxb- and xapp-. */
    readonly token_rotation_enabled: boolean;
  };
}

/** The app name Slack will accept: trimmed, single-spaced, at most 35 characters; blank means the default. */
export function normalizeSlackAppName(raw: string | null | undefined): string {
  const name = (raw ?? "").replace(/\s+/g, " ").trim().slice(0, SLACK_APP_NAME_MAX_LENGTH).trim();
  return name.length > 0 ? name : DEFAULT_SLACK_APP_NAME;
}

export function buildSlackAppManifest(
  preset: SlackManifestPreset = DEFAULT_SLACK_MANIFEST_PRESET,
  appName?: string | null,
  toolOptIns?: SlackManifestToolOptIns | null,
): SlackAppManifest {
  const name = normalizeSlackAppName(appName);
  const recommended = preset === "recommended";
  const extra = slackToolOptInScopes(toolOptIns);
  const presetScopes: readonly string[] = recommended ? RECOMMENDED_BOT_SCOPES : MINIMAL_BOT_SCOPES;
  const botScopes = [...presetScopes, ...extra.bot.filter((scope) => !presetScopes.includes(scope))];
  return {
    display_information: { name },
    features: {
      app_home: { messages_tab_enabled: true, messages_tab_read_only_enabled: false },
      bot_user: { display_name: name },
      agent_view: { agent_description: SLACK_AGENT_DESCRIPTION },
    },
    oauth_config: { scopes: { bot: botScopes, ...(extra.user.length > 0 ? { user: [...extra.user] } : {}) } },
    settings: {
      event_subscriptions: { bot_events: [...(recommended ? RECOMMENDED_BOT_EVENTS : MINIMAL_BOT_EVENTS)] },
      interactivity: { is_enabled: true },
      socket_mode_enabled: true,
      token_rotation_enabled: false,
    },
  };
}

type YamlValue = string | number | boolean | readonly YamlValue[] | { readonly [key: string]: YamlValue };

// Every string is written double-quoted (JSON escaping is valid YAML), so a name holding ":" or "#" stays a string.
function yamlLines(value: YamlValue, indent: string): string[] {
  if (Array.isArray(value)) {
    return value.flatMap((item) =>
      typeof item === "object" && item !== null
        ? ["" + indent + "-", ...yamlLines(item, indent + "  ")]
        : ["" + indent + "- " + yamlScalar(item)],
    );
  }
  if (typeof value === "object" && value !== null) {
    return Object.entries(value as { readonly [key: string]: YamlValue }).flatMap(([key, child]) =>
      typeof child === "object" && child !== null
        ? ["" + indent + key + ":", ...yamlLines(child, indent + "  ")]
        : ["" + indent + key + ": " + yamlScalar(child)],
    );
  }
  return ["" + indent + yamlScalar(value)];
}

function yamlScalar(value: YamlValue): string {
  return typeof value === "string" ? JSON.stringify(value) : String(value);
}

export function slackManifestYaml(manifest: SlackAppManifest): string {
  return yamlLines(manifest as unknown as YamlValue, "").join("\n") + "\n";
}

export function slackManifestJson(manifest: SlackAppManifest): string {
  return JSON.stringify(manifest, null, 2) + "\n";
}

/** Slack's create-from-manifest link: the YAML encoded once, newlines and indentation kept. */
export function slackCreateAppUrl(yaml: string): string {
  return SLACK_CREATE_APP_BASE_URL + encodeURIComponent(yaml);
}

export interface SlackManifestBundle {
  readonly preset: SlackManifestPreset;
  readonly appName: string;
  readonly manifest: SlackAppManifest;
  readonly yaml: string;
  readonly json: string;
  readonly createUrl: string;
  /** True when the link is longer than SLACK_MANIFEST_URL_SAFE_LENGTH: say so and point at Copy YAML. */
  readonly urlTooLong: boolean;
}

export function slackManifestBundle(
  preset: SlackManifestPreset = DEFAULT_SLACK_MANIFEST_PRESET,
  appName?: string | null,
  toolOptIns?: SlackManifestToolOptIns | null,
): SlackManifestBundle {
  const manifest = buildSlackAppManifest(preset, appName, toolOptIns);
  const yaml = slackManifestYaml(manifest);
  const createUrl = slackCreateAppUrl(yaml);
  return {
    preset,
    appName: manifest.display_information.name,
    manifest,
    yaml,
    json: slackManifestJson(manifest),
    createUrl,
    urlTooLong: createUrl.length > SLACK_MANIFEST_URL_SAFE_LENGTH,
  };
}

// Tokens

/** What a pasted Slack token is, read from its prefix only; the value itself is never kept or shown. */
export type SlackTokenKind = "app" | "bot" | "user" | "other_slack" | "unknown" | "empty";

export type SlackTokenField = "appToken" | "botToken";

export function classifySlackToken(raw: string | null | undefined): SlackTokenKind {
  const value = (raw ?? "").trim();
  if (value.length === 0) return "empty";
  const lower = value.toLowerCase();
  if (lower.startsWith("xapp-")) return "app";
  if (lower.startsWith("xoxb-")) return "bot";
  if (lower.startsWith("xoxp-")) return "user";
  if (/^xox[a-z]-/.test(lower)) return "other_slack";
  return "unknown";
}

/** The field a token belongs in, or null when it belongs in neither (a user token, a typo). */
export function slackTokenHome(kind: SlackTokenKind): SlackTokenField | null {
  return kind === "app" ? "appToken" : kind === "bot" ? "botToken" : null;
}

export type SlackTokenFieldCheck =
  | { readonly kind: "empty" }
  | { readonly kind: "ok" }
  /** The token is the other field's kind: offer to move it there. */
  | { readonly kind: "swap"; readonly belongsIn: SlackTokenField }
  /** A user token (xoxp-) or another Slack token GOAT does not use. */
  | { readonly kind: "wrong_kind"; readonly found: "user" | "other_slack" }
  | { readonly kind: "invalid" };

export function checkSlackTokenField(field: SlackTokenField, raw: string | null | undefined): SlackTokenFieldCheck {
  const kind = classifySlackToken(raw);
  if (kind === "empty") return { kind: "empty" };
  const home = slackTokenHome(kind);
  if (home === field) return { kind: "ok" };
  if (home !== null) return { kind: "swap", belongsIn: home };
  if (kind === "user" || kind === "other_slack") return { kind: "wrong_kind", found: kind };
  return { kind: "invalid" };
}

export interface SlackTokenPair {
  readonly appToken: string;
  readonly botToken: string;
}

/**
 * Moves a token pasted into the wrong field to its own one. Both swapped when each holds the other's kind;
 * a token already in its right field is never overwritten. Returns null when nothing can move.
 */
export function swapSlackTokens<T extends SlackTokenPair>(tokens: T, from: SlackTokenField): T | null {
  const to: SlackTokenField = from === "appToken" ? "botToken" : "appToken";
  if (checkSlackTokenField(from, tokens[from]).kind !== "swap") return null;
  const target = checkSlackTokenField(to, tokens[to]);
  if (target.kind === "ok") return null;
  return { ...tokens, [to]: tokens[from].trim(), [from]: target.kind === "swap" ? tokens[to].trim() : "" };
}

/** What the person sends the bot in a Slack DM to link their account. */
export function slackLinkCommand(code: string): string {
  return "link " + code.trim();
}

const SLACK_TOKEN_TEXT = /\b(?:xapp|xox[a-z])-[A-Za-z0-9-]*/gi;
/** Slack signing secrets are 32 hex digits. */
const SLACK_SIGNING_SECRET_TEXT = /\b[0-9a-f]{32}\b/gi;

/** Host or Slack text made safe to show: anything shaped like a Slack token or signing secret is replaced. */
export function redactSlackSecrets(text: string): string {
  return text.replace(SLACK_TOKEN_TEXT, "[redacted]").replace(SLACK_SIGNING_SECRET_TEXT, "[redacted]");
}

