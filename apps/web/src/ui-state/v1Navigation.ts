// Resolves lifted v1 router navigations (setV1Navigator) onto GOAT 2's UiState patches.
import type { Project } from "@goat2/contracts-rs";
import type { UiState } from "./uiState.ts";
// SettingsMode's copy of the Machines path: MachinesSettingsPage itself is Settings-route code the entry must not load.
import { SETTINGS_FLEET_PATH, SETTINGS_GENERAL_PATH, SETTINGS_MACHINES_PATH, SETTINGS_PROJECTS_PATH } from "../settings/SettingsMode.tsx";
import { threadKey } from "../host/threadIdentity.ts";

const GOAT2_LOCAL_ENVIRONMENT_ID = "goat2-local";

export interface V1NavigationTarget {
  readonly pathname: string;
  readonly search?: Readonly<Record<string, unknown>>;
  readonly hashOnly?: boolean;
}

export interface V1NavigationContext {
  readonly bots: ReadonlyArray<{ readonly botId: string; readonly threadId: string | null }>;
  readonly projects: ReadonlyArray<Pick<Project, "id" | "workspaceRoot">>;
}

function stringSearch(search: Readonly<Record<string, unknown>> | undefined): Record<string, string> {
  if (!search) return {};
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(search)) {
    if (typeof value === "string") out[key] = value;
  }
  return out;
}

/** Translates a v1 route target from lifted components (CommandPalette, Inbox, Settings) into a GOAT 2 UiState patch. */
export function resolveV1Navigation(
  to: V1NavigationTarget,
  ctx: V1NavigationContext,
): Partial<UiState> | null {
  // The lifted settings page clears a handled target without changing routes.
  if (to.hashOnly) return null;
  const pathname = to.pathname;
  if (pathname === "/decisions") {
    return { mode: "inbox" };
  }
  if (pathname === "/fleet" || pathname === "/fleet/") {
    return {
      mode: "settings",
      settingsPath: SETTINGS_FLEET_PATH,
      settingsSearch: stringSearch(to.search),
    };
  }
  if (pathname === "/usage" || pathname === "/usage/") {
    return { mode: "usage" };
  }
  if (pathname === "/pull-requests" || pathname === "/pull-requests/") {
    return { mode: "pulls" };
  }
  if (pathname === "/settings" || pathname === "/settings/") {
    return {
      mode: "settings",
      settingsPath: SETTINGS_GENERAL_PATH,
      settingsSearch: stringSearch(to.search),
    };
  }
  if (pathname === "/settings/connections") {
    return {
      mode: "settings",
      settingsPath: SETTINGS_MACHINES_PATH,
      settingsSearch: stringSearch(to.search),
    };
  }
  if (pathname.startsWith("/settings/")) {
    return {
      mode: "settings",
      settingsPath: pathname,
      settingsSearch: stringSearch(to.search),
    };
  }

  // Must run BEFORE the two-segment thread regex so "/projects/<projectKey>" never false-matches as a threadId.
  const projectMatch = /^\/projects\/([^/]+)$/.exec(pathname);
  if (projectMatch) {
    const projectKey = projectMatch[1];
    if (projectKey === undefined) return null;
    const decodedKey = decodeURIComponent(projectKey);
    const matched =
      ctx.projects.find(
        (p) =>
          p.id === decodedKey ||
          decodedKey.endsWith(`:${p.id}`) ||
          p.workspaceRoot === decodedKey,
      ) ?? null;
    return {
      mode: "settings",
      settingsPath: SETTINGS_PROJECTS_PATH,
      settingsSearch: matched ? { projectId: matched.id } : {},
    };
  }

  const threadMatch = /^\/([^/]+)\/([^/]+)$/.exec(pathname);
  if (threadMatch) {
    const rawEnv = threadMatch[1];
    const rawThread = threadMatch[2];
    if (rawEnv === undefined || rawThread === undefined) return null;
    const envId = decodeURIComponent(rawEnv);
    const decoded = decodeURIComponent(rawThread);
    const isRemote = envId.length > 0 && envId !== GOAT2_LOCAL_ENVIRONMENT_ID;
    if (!isRemote) {
      const matchBot = ctx.bots.find((b) => b.threadId === decoded);
      if (matchBot) {
        return { mode: "bots", botId: matchBot.botId, panelThreadId: null };
      }
    }
    return {
      mode: "threads",
      threadId: isRemote ? threadKey(decoded, { nodeId: envId }) : decoded,
    };
  }

  return null;
}
