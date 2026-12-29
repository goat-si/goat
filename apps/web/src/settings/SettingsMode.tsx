// Canonical 5-group · 15-page Settings paths + permanent redirects for retired legacy routes (IA-RULE-02).
import type { ChannelPlatform } from "@goat2/contracts-rs";
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import type { UiState } from "../ui-state/uiState.ts";

// Canonical 15 Settings pages (5 groups):
// App (3): General, Appearance, Account
export const SETTINGS_GENERAL_PATH = "/settings/general";
export const SETTINGS_APPEARANCE_PATH = "/settings/appearance";
export const SETTINGS_ACCOUNT_PATH = "/settings/account";
// Agents (3): Providers, Bots & Channels, Skills & MCP
export const SETTINGS_PROVIDERS_PATH = "/settings/providers";
export const SETTINGS_BOTS_CHANNELS_PATH = "/settings/bots-channels";
export const SETTINGS_SKILLS_MCP_PATH = "/settings/skills-mcp";
// Controls (4): Computer use, Browser, Phone & Devices, Vault & Secrets
export const SETTINGS_COMPUTER_USE_PATH = "/settings/computer-use";
export const SETTINGS_BROWSER_PATH = "/settings/browser";
export const SETTINGS_DEVICES_PATH = "/settings/devices";
export const SETTINGS_SECRETS_PATH = "/settings/secrets";
// Workspace (2): Projects & Git, Memory & Storage
export const SETTINGS_PROJECTS_GIT_PATH = "/settings/projects-git";
export const SETTINGS_MEMORY_STORAGE_PATH = "/settings/memory-storage";
// System (3): Fleet, Machines, Security & System
export const SETTINGS_FLEET_PATH = "/settings/fleet";
export const SETTINGS_MACHINES_PATH = "/settings/machines";
export const SETTINGS_SECURITY_SYSTEM_PATH = "/settings/security-system";

// Legacy paths preserved as constants for permanent redirects and backward compatibility.
export const SETTINGS_CONTROL_PATH = "/settings/control";
export const SETTINGS_CONNECTORS_PATH = "/settings/connectors";
export const SETTINGS_GOAT_BOT_PATH = "/settings/goat-bot";
export const SETTINGS_INTEGRATIONS_PATH = "/settings/integrations";
export const SETTINGS_KEYBINDINGS_PATH = "/settings/keybindings";
export const SETTINGS_SHORTCUTS_PATH = "/settings/shortcuts";
export const SETTINGS_VOICE_PATH = "/settings/voice";
export const SETTINGS_ARCHIVED_PATH = "/settings/archived";
export const SETTINGS_SNAP_SHOT_PATH = "/settings/snap-shot";
export const SETTINGS_PROJECTS_PATH = "/settings/projects";
export const SETTINGS_SOURCE_CONTROL_PATH = "/settings/source-control";
export const SETTINGS_CHANNELS_PATH = "/settings/channels";
export const SETTINGS_STORAGE_PATH = "/settings/storage";
export const SETTINGS_MEMORY_PATH = "/settings/memory";
export const SETTINGS_DEVELOPER_PATH = "/settings/developer";
export const SETTINGS_ABOUT_PATH = "/settings/about";
export const SETTINGS_ROUTINES_PATH = "/settings/routines";
export const SETTINGS_NOTIFICATIONS_LEGACY_PATH = "/settings/notifications";
export const SETTINGS_PERMISSIONS_LEGACY_PATH = "/settings/permissions";

export type CanonicalSettingsPath =
  | typeof SETTINGS_GENERAL_PATH
  | typeof SETTINGS_APPEARANCE_PATH
  | typeof SETTINGS_ACCOUNT_PATH
  | typeof SETTINGS_PROVIDERS_PATH
  | typeof SETTINGS_BOTS_CHANNELS_PATH
  | typeof SETTINGS_SKILLS_MCP_PATH
  | typeof SETTINGS_COMPUTER_USE_PATH
  | typeof SETTINGS_BROWSER_PATH
  | typeof SETTINGS_DEVICES_PATH
  | typeof SETTINGS_SECRETS_PATH
  | typeof SETTINGS_PROJECTS_GIT_PATH
  | typeof SETTINGS_MEMORY_STORAGE_PATH
  | typeof SETTINGS_FLEET_PATH
  | typeof SETTINGS_MACHINES_PATH
  | typeof SETTINGS_SECURITY_SYSTEM_PATH;

export type GeneralSettingsTab = "general" | "notifications" | "shortcuts";
export type ControlSettingsTab = "computer" | "browser" | "devices";
export type MemoryStorageTab = "memory" | "storage" | "archived";
export type SecuritySystemTab = "secrets" | "agent-approvals" | "os-permissions" | "developer" | "about";
export type FleetSettingsTab = "table" | "routing" | "analysis";

export function parseSettingsChannel(raw: string | null | undefined): ChannelPlatform | null {
  if (raw === "slack" || raw === "discord" || raw === "telegram") return raw;
  return null;
}

/** Font smoothing renders on any Mac, in the desktop app and in a browser (TypographySettings.tsx FontSmoothingRow). */
export function isMacSettingsPlatform(): boolean {
  return typeof navigator !== "undefined" && isMacPlatform(navigator.platform ?? "");
}

/** OS permissions render in the desktop app on macOS, Windows and Linux (PermissionsPage.tsx permissionsAvailable). */
export function osPermissionsSettingsAvailable(): boolean {
  const platform = typeof window === "undefined" ? undefined : window.goat2Desktop?.platform;
  return platform === "darwin" || platform === "win32" || platform === "linux";
}

/** The certificate trust card renders only with the desktop bridge (CertTrustSettingsCard.tsx). */
export function certTrustSettingsAvailable(): boolean {
  return typeof window !== "undefined" && Boolean(window.goat2Desktop?.preview?.certTrust);
}

export type ResolvedSettingsRoute =
  | { readonly kind: "redirect-mode"; readonly patch: Partial<UiState> }
  | {
      readonly kind: "settings";
      readonly canonicalPath: CanonicalSettingsPath;
      readonly tab?: string;
      readonly anchor?: string;
      readonly search: Record<string, string>;
      readonly redirected: boolean;
    };

/** Preserve ?scopeMachine= across any Settings search transition. */
export function withPreservedScope(
  currentSearch: Readonly<Record<string, string>> | undefined,
  extra: Readonly<Record<string, string>> = {},
): Record<string, string> {
  const scopeMachine = currentSearch?.scopeMachine;
  return scopeMachine ? { scopeMachine, ...extra } : { ...extra };
}

function cleanHash(hash?: string): string {
  if (!hash) return "";
  return hash.startsWith("#") ? hash.slice(1) : hash;
}

function resolveGeneralTab(search?: Readonly<Record<string, string>>, hash?: string): GeneralSettingsTab {
  const tab = search?.tab;
  if (tab === "notifications" || tab === "shortcuts" || tab === "general") return tab;
  const h = cleanHash(hash);
  if (h === "notifications" || h === "thread-notifications") return "notifications";
  if (h === "shortcuts" || h === "keybindings" || h === "voice" || h === "snapshots" || h === "snap-shot") {
    return "shortcuts";
  }
  return "general";
}

function resolveMemoryStorageTab(search?: Readonly<Record<string, string>>, hash?: string): MemoryStorageTab {
  const tab = search?.tab;
  if (tab === "memory" || tab === "storage" || tab === "archived") return tab;
  const h = cleanHash(hash);
  if (h === "storage" || h.startsWith("storage-")) return "storage";
  if (h === "archived") return "archived";
  return "memory";
}

function resolveSecuritySystemTab(search?: Readonly<Record<string, string>>, hash?: string): SecuritySystemTab {
  const tab = search?.tab;
  if (tab === "secrets" || tab === "agent-approvals" || tab === "os-permissions" || tab === "developer" || tab === "about") return tab;
  const h = cleanHash(hash);
  if (h === "secrets" || h === "vault" || h === "vault-passkeys" || h === "certificates") return "secrets";
  if (h === "agent-approvals") return "agent-approvals";
  if (h === "developer" || h === "diagnostics") return "developer";
  if (h === "about" || h === "app-version" || h === "app-updates" || h === "open-source-licenses") return "about";
  return "os-permissions";
}

function resolveFleetTab(search?: Readonly<Record<string, string>>, hash?: string): FleetSettingsTab {
  const tab = search?.tab;
  if (tab === "table" || tab === "routing" || tab === "analysis") return tab;
  const h = cleanHash(hash);
  if (h === "routing" || h === "fleet-routing-panel" || h === "tailscale" || h === "remote-mcp") return "routing";
  if (h === "analysis" || h === "fleet-analysis-panel") return "analysis";
  return "table";
}

/**
 * Permanently resolves any canonical or legacy `/settings/*` path into either a top-level mode redirect
 * (Routines) or a canonical 13-page Settings destination with preserved search & scopeMachine.
 */
export function resolveSettingsRoute(
  rawPath: string | undefined,
  rawSearch?: Readonly<Record<string, string>>,
  rawHash?: string,
): ResolvedSettingsRoute {
  const path = (rawPath ?? SETTINGS_GENERAL_PATH).replace(/\/+$/, "") || SETTINGS_GENERAL_PATH;
  const search: Record<string, string> = rawSearch ? { ...rawSearch } : {};
  const hashAnchor = cleanHash(rawHash);

  // Mode redirects (Dual-Home elimination: Routines -> Routines rail).
  // Always reset settingsPath back to General so subsequent Cmd+, / Settings clicks never loop.
  if (path === SETTINGS_ROUTINES_PATH || path === "/settings/scheduled-tasks") {
    return { kind: "redirect-mode", patch: { mode: "routines", settingsPath: SETTINGS_GENERAL_PATH } };
  }

  // Group 1: App
  if (path === "/settings" || path === SETTINGS_GENERAL_PATH) {
    const tab = resolveGeneralTab(search, rawHash);
    return {
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search,
      redirected: path !== SETTINGS_GENERAL_PATH,
    };
  }
  if (path === SETTINGS_NOTIFICATIONS_LEGACY_PATH) {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab: "notifications",
      anchor: hashAnchor || "notifications",
      search: { ...search, tab: "notifications" },
      redirected: true,
    };
  }
  if (path === SETTINGS_KEYBINDINGS_PATH || path === SETTINGS_SHORTCUTS_PATH) {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab: "shortcuts",
      anchor: hashAnchor || "shortcuts",
      search: { ...search, tab: "shortcuts" },
      redirected: true,
    };
  }
  if (path === SETTINGS_VOICE_PATH) {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab: "shortcuts",
      anchor: hashAnchor || "voice",
      search: { ...search, tab: "shortcuts" },
      redirected: true,
    };
  }
  if (path === SETTINGS_SNAP_SHOT_PATH || path === "/settings/snapshots" || path === "/settings/snapshot") {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab: "shortcuts",
      anchor: hashAnchor || "snapshots",
      search: { ...search, tab: "shortcuts" },
      redirected: true,
    };
  }
  if (path === SETTINGS_APPEARANCE_PATH) {
    return { kind: "settings", canonicalPath: SETTINGS_APPEARANCE_PATH, search, redirected: false };
  }
  if (path === SETTINGS_ACCOUNT_PATH) {
    return { kind: "settings", canonicalPath: SETTINGS_ACCOUNT_PATH, search, redirected: false };
  }

  // Group 2: Agents
  if (path === SETTINGS_PROVIDERS_PATH) {
    return { kind: "settings", canonicalPath: SETTINGS_PROVIDERS_PATH, search, redirected: false };
  }
  if (path === SETTINGS_BOTS_CHANNELS_PATH || path === SETTINGS_GOAT_BOT_PATH || path === SETTINGS_CHANNELS_PATH) {
    const channel = parseSettingsChannel(search.channel);
    const nextSearch = channel ? { ...search, channel } : search;
    return {
      kind: "settings",
      canonicalPath: SETTINGS_BOTS_CHANNELS_PATH,
      ...(path === SETTINGS_CHANNELS_PATH && !channel ? { anchor: "channels" } : {}),
      search: nextSearch,
      redirected: path !== SETTINGS_BOTS_CHANNELS_PATH,
    };
  }
  const channelDeepLink =
    path === "/settings/slack" || path === "/settings/channels/slack"
      ? "slack"
      : path === "/settings/discord" || path === "/settings/channels/discord"
        ? "discord"
        : path === "/settings/telegram" || path === "/settings/channels/telegram"
          ? "telegram"
          : null;
  if (channelDeepLink !== null) {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_BOTS_CHANNELS_PATH,
      search: { ...search, channel: channelDeepLink },
      redirected: true,
    };
  }
  if (
    path === SETTINGS_SKILLS_MCP_PATH ||
    path === SETTINGS_INTEGRATIONS_PATH ||
    path === SETTINGS_CONNECTORS_PATH
  ) {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_SKILLS_MCP_PATH,
      search,
      redirected: path !== SETTINGS_SKILLS_MCP_PATH,
    };
  }

  // Group 3: Workspace
  if (path === SETTINGS_PROJECTS_GIT_PATH || path === SETTINGS_PROJECTS_PATH || path === SETTINGS_SOURCE_CONTROL_PATH) {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_PROJECTS_GIT_PATH,
      ...(path === SETTINGS_SOURCE_CONTROL_PATH ? { anchor: hashAnchor || "source-control" } : hashAnchor ? { anchor: hashAnchor } : {}),
      search,
      redirected: path !== SETTINGS_PROJECTS_GIT_PATH,
    };
  }
  if (
    path === SETTINGS_MEMORY_STORAGE_PATH ||
    path === SETTINGS_MEMORY_PATH ||
    path === SETTINGS_STORAGE_PATH ||
    path === SETTINGS_ARCHIVED_PATH
  ) {
    const tab: MemoryStorageTab =
      path === SETTINGS_STORAGE_PATH
        ? "storage"
        : path === SETTINGS_ARCHIVED_PATH
          ? "archived"
          : path === SETTINGS_MEMORY_PATH
            ? "memory"
            : resolveMemoryStorageTab(search, rawHash);
    return {
      kind: "settings",
      canonicalPath: SETTINGS_MEMORY_STORAGE_PATH,
      tab,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search: { ...search, tab },
      redirected: path !== SETTINGS_MEMORY_STORAGE_PATH,
    };
  }

  // Group 3: Controls (Unified 3-tab Control hub alias + canonical Computer use, Browser, Phone & Devices, Vault & Secrets)
  if (path === SETTINGS_CONTROL_PATH) {
    const rawTab = (search.tab ?? hashAnchor).toLowerCase();
    const { tab: _consumedTab, ...restSearch } = search;
    const canonicalPath =
      rawTab === "browser"
        ? SETTINGS_BROWSER_PATH
        : rawTab === "devices" || rawTab === "phone" || rawTab === "phone-use"
          ? SETTINGS_DEVICES_PATH
          : SETTINGS_COMPUTER_USE_PATH;
    return {
      kind: "settings",
      canonicalPath,
      search: restSearch,
      redirected: true,
    };
  }
  if (path === SETTINGS_COMPUTER_USE_PATH) {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_COMPUTER_USE_PATH,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search,
      redirected: false,
    };
  }
  if (path === SETTINGS_BROWSER_PATH || path === "/settings/extension" || path === "/settings/chrome-extension") {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_BROWSER_PATH,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search,
      redirected: path !== SETTINGS_BROWSER_PATH,
    };
  }
  if (path === SETTINGS_DEVICES_PATH || path === "/settings/phone" || path === "/settings/phone-use") {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_DEVICES_PATH,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search,
      redirected: path !== SETTINGS_DEVICES_PATH,
    };
  }
  if (path === SETTINGS_SECRETS_PATH || path === "/settings/vault") {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_SECRETS_PATH,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search,
      redirected: path !== SETTINGS_SECRETS_PATH,
    };
  }

  // Group 5: System
  if (
    path === SETTINGS_SECURITY_SYSTEM_PATH ||
    path === SETTINGS_PERMISSIONS_LEGACY_PATH ||
    path === SETTINGS_DEVELOPER_PATH ||
    path === "/settings/diagnostics" ||
    path === SETTINGS_ABOUT_PATH
  ) {
    const tab: SecuritySystemTab =
      path === SETTINGS_PERMISSIONS_LEGACY_PATH
        ? "os-permissions"
        : path === SETTINGS_DEVELOPER_PATH || path === "/settings/diagnostics"
          ? "developer"
          : path === SETTINGS_ABOUT_PATH
            ? "about"
            : resolveSecuritySystemTab(search, rawHash);
    return {
      kind: "settings",
      canonicalPath: SETTINGS_SECURITY_SYSTEM_PATH,
      tab,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search: { ...search, tab },
      redirected: path !== SETTINGS_SECURITY_SYSTEM_PATH,
    };
  }

  if (path === SETTINGS_FLEET_PATH || path === "/fleet") {
    if (search.tab === "devices" || hashAnchor === "devices") {
      const { tab: _droppedTab, ...restSearch } = search;
      return {
        kind: "settings",
        canonicalPath: SETTINGS_DEVICES_PATH,
        search: restSearch,
        redirected: true,
      };
    }
    const tab = resolveFleetTab(search, rawHash);
    return {
      kind: "settings",
      canonicalPath: SETTINGS_FLEET_PATH,
      tab,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search: search.tab || tab !== "table" ? { ...search, tab } : search,
      redirected: path !== SETTINGS_FLEET_PATH,
    };
  }
  if (path === SETTINGS_MACHINES_PATH || path === "/settings/connections" || path === "/settings/hub") {
    return {
      kind: "settings",
      canonicalPath: SETTINGS_MACHINES_PATH,
      ...(hashAnchor ? { anchor: hashAnchor } : {}),
      search,
      redirected: path !== SETTINGS_MACHINES_PATH,
    };
  }

  // Fallback: default cleanly to General instead of PlannedSettingsPage stub.
  return {
    kind: "settings",
    canonicalPath: SETTINGS_GENERAL_PATH,
    tab: "general",
    search,
    redirected: true,
  };
}
