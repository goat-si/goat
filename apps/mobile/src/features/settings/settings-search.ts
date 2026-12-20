import { foldSearchQuery, rankSearchItems, scoreSearchTerms } from "@goat2/shared/paletteSearch";
import { isGoatConnectEnabled } from "@goat2/client/goat-connect";

import type { SettingsPageTarget } from "./components/settings-page-targets";
import type { GoatSettingsPageTarget } from "./components/goat-settings-page-targets";

/** What each page holds besides its row's label, so search finds a setting by its own name. */
const SETTINGS_SEARCH_TERMS = {
  account: ["sign in", "sign out", "login", "clerk", "connect"],
  SettingsAccount: [
    "account",
    "profile",
    "sign out",
    "delete account",
    "unbind",
    "mesh",
    "early access",
    "relay",
  ],
  SettingsEnvironments: [
    "paired hosts",
    "direct host",
    "hosts",
    "devices",
    "fleet",
    "machines",
    "default machine",
    "environments",
    "servers",
    "connections",
    "pair",
    "add environment",
    "remote",
    "tailscale",
  ],
  SettingsNotifications: ["push", "alerts", "live activity", "agent activity"],
  SettingsAppearance: [
    "theme",
    "dark mode",
    "light mode",
    "colors",
    "font size",
    "text size",
    "code",
    "diffs",
    "terminal",
    "word break",
    "math",
  ],
  SettingsLanguage: ["language", "locale", "translation", "english"],
  SettingsNavigation: ["tabs", "tab order", "reorder", "hide tabs"],
  SettingsKeyboard: ["return key", "send message", "new line", "hardware keyboard"],
  SettingsMicrophone: [
    "voice",
    "live voice",
    "dictation",
    "audio input",
    "bluetooth",
    "elevenlabs",
    "openai",
    "gemini",
    "grok",
    "xai",
    "byok",
    "tts",
  ],
  SettingsScheduledTasks: ["automations", "schedule", "cron", "recurring", "webhook"],
  SettingsProjectOverview: ["project", "checkouts", "worktrees", "delete project"],
  SettingsOrganization: ["project grouping", "group projects", "organization", "sidebar"],
  SettingsThreads: [
    "auto-settle",
    "settle",
    "snooze",
    "usage limits",
    "auto-resume",
    "working section",
    "use last project",
    "tool calls in chat",
    "hide tool calls",
    "commands edits searches",
    "work log",
    "zen",
    "final answers only",
  ],
  SettingsFollowUp: ["queue", "steer", "while the agent is running"],
  SettingsArchive: ["archive", "archived", "restore", "unarchive"],
  SettingsProviderAccounts: ["codex", "claude", "cursor", "opencode", "sign in", "login", "auth"],
  SettingsEnvironmentNewThreads: [
    "default workspace",
    "worktree",
    "submodules",
    "default permissions",
    "access",
  ],
  SettingsEnvironmentSourceControl: [
    "git",
    "branch naming",
    "pull requests",
    "co-authors",
    "agent credits",
    "default branch",
    "automatically pull",
    "worktrees",
    "clone into host folders",
    "ghq",
    "start from remote",
  ],
  SettingsEnvironmentAgentBehavior: ["response streaming", "preview browser", "browser access"],
  SettingsEnvironmentMaintenance: [
    "updates",
    "provider updates",
    "restart",
    "manage environments",
    "worktree cleanup",
    "keep recent worktrees",
    "unused days",
    "clean up when archived",
    "uncommitted changes",
    "keep snapshots",
  ],
  SettingsHubNodes: ["hub", "devices", "nodes", "machines", "child", "ready", "continue setup"],
  SettingsGoatBot: ["bot", "home"],
  SettingsChannels: [
    "slack",
    "discord",
    "telegram",
    "channels",
    "oauth",
    "deep link",
    "bot",
    "workspace",
    "server",
    "link code",
    "manifest",
    "socket mode",
  ],
  SettingsConnectors: [
    "connectors",
    "mcp",
    "gmail",
    "google workspace",
    "github",
    "notion",
    "linear",
    "figma",
    "apple apps",
    "oauth",
    "standing grants",
    "draft to send",
  ],
  SettingsDecisionInbox: ["decisions", "questions", "approvals"],
  SettingsAbout: [
    "version",
    "diagnostics",
    "client storage",
    "cache",
    "legal",
    "privacy",
    "terms",
    "open source licenses",
    "experimental",
    "transport",
    "rust",
    "pen",
  ],
} satisfies Partial<
  Record<SettingsPageTarget | GoatSettingsPageTarget | "account", readonly string[]>
>;
const termsById: ReadonlyMap<string, readonly string[]> = new Map(
  Object.entries(SETTINGS_SEARCH_TERMS),
);

export interface SettingsSearchRow {
  readonly id: string;
  readonly label: string;
  readonly searchTerms?: readonly string[];
}

export interface SettingsSearchSection<Row extends SettingsSearchRow> {
  readonly title?: string;
  readonly rows: readonly Row[];
}

/**
 * Keeps the rows whose label, section, or page contents match `query`, in list order, and drops
 * sections left empty. Matching is the command palette's, so both searches agree.
 */
export function filterSettingsSections<
  Row extends SettingsSearchRow,
  Section extends SettingsSearchSection<Row>,
>(sections: readonly Section[], query: string): Section[] {
  const normalizedQuery = foldSearchQuery(query);
  const rows = sections.flatMap((section) =>
    section.rows.map((row) => ({ row, section: section.title })),
  );
  const matched = normalizedQuery
    ? new Set(
        rankSearchItems(rows, ({ row, section }, options) =>
          scoreSearchTerms(
            normalizedQuery,
            [
              row.label,
              ...(row.searchTerms ?? []),
              ...(section ? [section] : []),
              ...(termsById.get(row.id) ?? []),
              ...(row.id === "SettingsHubNodes" && isGoatConnectEnabled()
                ? ["connect", "access", "grant", "revoke"]
                : []),
            ],
            options,
          ),
        ).map(({ item }) => item.row),
      )
    : null;
  return sections.flatMap((section) => {
    const kept = matched ? section.rows.filter((row) => matched.has(row)) : section.rows;
    return kept.length ? [{ ...section, rows: kept }] : [];
  });
}
