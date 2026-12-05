/**
 * Slack app manifest for GOAT's Socket Mode agent: a pure generator (JSON object), a YAML
 * renderer for copy/paste, and the `api.slack.com/apps?new_app=1` deep link that opens Slack's
 * "create app from manifest" flow prefilled.
 *
 * `recommended` turns on the agent surfaces (`features.agent_view`, Messages tab, Assistant and
 * agent-session events, streaming/status/reaction scopes, channel picker scopes); `minimal` is
 * the smallest bot that can answer DMs and mentions. Both run over Socket Mode with
 * interactivity on (approval and question buttons arrive as `block_actions`).
 */

export type SlackManifestProfile = "recommended" | "minimal";

export interface SlackManifestOptions {
  readonly appName: string;
  readonly description?: string;
  readonly botDisplayName?: string;
  /** Shown on the agent's profile in Slack's agent view (recommended profile). */
  readonly agentDescription?: string;
  readonly backgroundColor?: string;
  readonly profile?: SlackManifestProfile;
}

export interface SlackAppManifest {
  readonly _metadata: { readonly major_version: number; readonly minor_version: number };
  readonly display_information: {
    readonly name: string;
    readonly description?: string;
    readonly background_color?: string;
  };
  readonly features: {
    readonly app_home: {
      readonly home_tab_enabled: boolean;
      readonly messages_tab_enabled: boolean;
      readonly messages_tab_read_only_enabled: boolean;
    };
    readonly bot_user: { readonly display_name: string; readonly always_online: boolean };
    readonly agent_view?: { readonly agent_description: string };
  };
  readonly oauth_config: { readonly scopes: { readonly bot: ReadonlyArray<string> } };
  readonly settings: {
    readonly event_subscriptions: { readonly bot_events: ReadonlyArray<string> };
    readonly interactivity: { readonly is_enabled: boolean };
    readonly org_deploy_enabled: boolean;
    readonly socket_mode_enabled: boolean;
    readonly token_rotation_enabled: boolean;
  };
}

export const SLACK_MANIFEST_MINIMAL_BOT_SCOPES: ReadonlyArray<string> = [
  "app_mentions:read",
  "channels:history",
  "chat:write",
  "groups:history",
  "im:history",
  "im:read",
  "im:write",
];

export const SLACK_MANIFEST_RECOMMENDED_BOT_SCOPES: ReadonlyArray<string> = [
  "app_mentions:read",
  "assistant:write",
  "channels:history",
  "channels:read",
  "chat:write",
  "chat:write.customize",
  "files:read",
  "groups:history",
  "groups:read",
  "im:history",
  "im:read",
  "im:write",
  "mpim:history",
  "reactions:write",
  "users:read",
];

export const SLACK_MANIFEST_MINIMAL_BOT_EVENTS: ReadonlyArray<string> = [
  "app_mention",
  "app_uninstalled",
  "message.im",
  "tokens_revoked",
];

export const SLACK_MANIFEST_RECOMMENDED_BOT_EVENTS: ReadonlyArray<string> = [
  "agent_session_stopped",
  "app_home_opened",
  "app_mention",
  "app_uninstalled",
  "assistant_thread_started",
  "message.channels",
  "message.groups",
  "message.im",
  "message.mpim",
  "tokens_revoked",
];

const MAX_APP_NAME_CHARS = 35;
const MAX_DESCRIPTION_CHARS = 139;
const MAX_BOT_DISPLAY_NAME_CHARS = 80;
const DEFAULT_AGENT_DESCRIPTION =
  "Runs your GOAT coding agents from Slack: ask in a DM or mention it in a thread.";
const HEX_COLOR = /^#[0-9a-fA-F]{6}$/;

function requireName(field: string, value: string, maxChars: number): string {
  const trimmed = typeof value === "string" ? value.trim() : "";
  if (trimmed.length === 0 || trimmed.length > maxChars) {
    throw new Error(field + " must be 1-" + String(maxChars) + " characters");
  }
  return trimmed;
}

/** Builds the manifest object (JSON form). */
export function buildSlackAppManifest(options: SlackManifestOptions): SlackAppManifest {
  const profile = options.profile ?? "recommended";
  const name = requireName("appName", options.appName, MAX_APP_NAME_CHARS);
  const botName = requireName(
    "botDisplayName",
    options.botDisplayName ?? name,
    MAX_BOT_DISPLAY_NAME_CHARS,
  );
  const description =
    options.description !== undefined
      ? requireName("description", options.description, MAX_DESCRIPTION_CHARS)
      : undefined;
  if (options.backgroundColor !== undefined && !HEX_COLOR.test(options.backgroundColor)) {
    throw new Error("backgroundColor must look like #1a2b3c");
  }
  const recommended = profile === "recommended";
  const agentDescription = (options.agentDescription ?? DEFAULT_AGENT_DESCRIPTION).trim();
  return {
    _metadata: { major_version: 1, minor_version: 1 },
    display_information: {
      name,
      ...(description !== undefined ? { description } : {}),
      ...(options.backgroundColor !== undefined
        ? { background_color: options.backgroundColor }
        : {}),
    },
    features: {
      app_home: {
        home_tab_enabled: false,
        messages_tab_enabled: true,
        messages_tab_read_only_enabled: false,
      },
      bot_user: { display_name: botName, always_online: true },
      ...(recommended
        ? { agent_view: { agent_description: agentDescription || DEFAULT_AGENT_DESCRIPTION } }
        : {}),
    },
    oauth_config: {
      scopes: {
        bot: [
          ...(recommended
            ? SLACK_MANIFEST_RECOMMENDED_BOT_SCOPES
            : SLACK_MANIFEST_MINIMAL_BOT_SCOPES),
        ],
      },
    },
    settings: {
      event_subscriptions: {
        bot_events: [
          ...(recommended
            ? SLACK_MANIFEST_RECOMMENDED_BOT_EVENTS
            : SLACK_MANIFEST_MINIMAL_BOT_EVENTS),
        ],
      },
      interactivity: { is_enabled: true },
      org_deploy_enabled: false,
      socket_mode_enabled: true,
      token_rotation_enabled: false,
    },
  };
}

function yamlScalar(value: unknown): string {
  if (typeof value === "boolean" || typeof value === "number") return String(value);
  // A JSON string is a valid YAML double-quoted scalar: no tag, anchor or injection survives it.
  return JSON.stringify(String(value));
}

function yamlLines(value: unknown, indent: number, out: string[]): void {
  const pad = " ".repeat(indent);
  if (Array.isArray(value)) {
    for (const item of value) out.push(pad + "- " + yamlScalar(item));
    return;
  }
  const record = value as Record<string, unknown>;
  for (const [key, child] of Object.entries(record)) {
    if (child === undefined) continue;
    if (Array.isArray(child)) {
      if (child.length === 0) {
        out.push(pad + key + ": []");
        continue;
      }
      out.push(pad + key + ":");
      yamlLines(child, indent + 2, out);
    } else if (typeof child === "object" && child !== null) {
      out.push(pad + key + ":");
      yamlLines(child, indent + 2, out);
    } else {
      out.push(pad + key + ": " + yamlScalar(child));
    }
  }
}

/** Renders the manifest as YAML (Slack's manifest editor accepts YAML or JSON). */
export function renderSlackManifestYaml(manifest: SlackAppManifest): string {
  const out: string[] = [];
  yamlLines(manifest, 0, out);
  return out.join("\n") + "\n";
}

/**
 * Deep link that opens Slack's "create an app from a manifest" flow with this manifest filled in
 * (`https://api.slack.com/apps?new_app=1&manifest_json=…`).
 */
export function encodeSlackManifestDeepLink(manifest: SlackAppManifest): string {
  return (
    "https://api.slack.com/apps?new_app=1&manifest_json=" +
    encodeURIComponent(JSON.stringify(manifest))
  );
}
