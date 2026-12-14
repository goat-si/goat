import type { NavMarkId } from "./perfTrace";

/**
 * Every root-stack route, grouped by the surface it belongs to. src/perf/routeInventory.test.ts parses Stack.tsx and
 * features/settings/goat-settings-screens.ts and fails when a route is added, renamed or removed without this table
 * following, so perf traces never drop a route silently.
 */
const ROUTE_GROUPS = {
  root: ["Home", "NotFound"],
  dev: ["ComponentCatalog"],
  bot: ["GoatBot"],
  thread: ["Thread"],
  "thread-detail": [
    "ThreadTerminal",
    "ThreadInspectorFullscreen",
    "ThreadDevicePreview",
    "ThreadBrowserPreview",
    "ThreadReview",
    "ThreadReviewComment",
    "ThreadFiles",
    "ThreadFile",
    "ThreadMcpApp",
    "ThreadAttachment",
    "ThreadSettingsSheet",
    "ThreadModelPicker",
    "ThreadQueue",
    "ThreadBackgroundWork",
    "ThreadAgents",
    "GitOverview",
    "ThreadPullRequests",
    "GitCommit",
    "GitBranches",
    "GitConfirm",
  ],
  "new-task": [
    "NewTaskProject",
    "NewTaskEnvironment",
    "NewTaskBranch",
    "NewTaskFiles",
    "NewTaskFile",
    "NewTaskAttachment",
    "NewTaskThreadSettings",
    "NewTaskModelPicker",
    "AddProject",
    "AddProjectRepository",
    "AddProjectDestination",
    "AddProjectLocal",
    "AddProjectNew",
  ],
  "pull-request": [
    "PullRequests",
    "PullRequest",
    "PullRequestGuideStop",
    "PullRequestFile",
    "PullRequestFiles",
    "PullRequestReviewers",
    "PullRequestLabels",
    "PullRequestFilterSearch",
    "PullRequestDiscussion",
    "PullRequestInlineComment",
    "PullRequestReview",
    "PullRequestEdit",
  ],
  notes: ["Notes", "Note", "NoteConflict", "NoteStartWork"],
  library: ["ArtifactViewer", "MediaStudio", "ProjectFiles", "Decisions"],
  connections: ["Connections", "ConnectionsNew", "Pair"],
  settings: [
    "Settings",
    "SettingsEnvironments",
    "SettingsEnvironmentDetail",
    "SettingsEnvironmentNewThreads",
    "SettingsEnvironmentSourceControl",
    "SettingsEnvironmentAgentBehavior",
    "SettingsProviderAccounts",
    "SettingsEnvironmentMaintenance",
    "SettingsNotifications",
    "SettingsThreads",
    "SettingsAbout",
    "SettingsEnvironmentNew",
    "SettingsArchive",
    "SettingsNavigation",
    "SettingsAppearance",
    "SettingsProjectGrouping",
    "SettingsOrganization",
    "SettingsLanguage",
    "SettingsProjectOverview",
    "SettingsKeyboard",
    "SettingsMicrophone",
    "SettingsFollowUp",
    "SettingsScheduledTasks",
    "SettingsScheduledTaskNew",
    "SettingsScheduledTaskEdit",
    "SettingsScheduledTaskBranch",
    "SettingsScheduledTaskModel",
    "SettingsClientStorage",
    "SettingsDiagnostics",
    "SettingsUsageAccount",
    "SettingsOpenSourceLicenses",
    "SettingsOpenSourceLicense",
    "SettingsUsage",
    "SettingsLegal",
    "SettingsAccount",
    "SettingsAccountDelete",
    "SettingsMemory",
    "SettingsGoatBot",
    "SettingsChannels",
    "SettingsConnectors",
    "SettingsHubNodes",
    "SettingsDecisionInbox",
  ],
} as const satisfies Record<string, ReadonlyArray<string>>;

export type MobileRouteGroup = keyof typeof ROUTE_GROUPS;
export type MobileRouteName = (typeof ROUTE_GROUPS)[MobileRouteGroup][number];

/**
 * Route name -> group, for every route in the root stack. The "dev" group holds the routes Stack.tsx registers only
 * in __DEV__ builds; every other route ships in release builds.
 */
export const MOBILE_ROUTE_INVENTORY: ReadonlyMap<string, MobileRouteGroup> = new Map(
  (Object.keys(ROUTE_GROUPS) as Array<MobileRouteGroup>).flatMap((group) =>
    ROUTE_GROUPS[group].map((name): [string, MobileRouteGroup] => [name, group]),
  ),
);

/** The group a route belongs to, or "unknown" for a name the inventory does not list. */
export function routeGroupOf(name: string | undefined): MobileRouteGroup | "unknown" {
  return (name === undefined ? undefined : MOBILE_ROUTE_INVENTORY.get(name)) ?? "unknown";
}

/**
 * The Part 12 navigation mark a root-stack transition measures: opening the GOAT Bot (NAV-02), a thread from the
 * bot (NAV-03) or a thread from Home and its sidebar (NAV-04). Workspace tab switches (NAV-01) stay inside Home and
 * are marked by the workspace tabs themselves.
 */
export function navMarkForTransition(from: string | undefined, to: string | undefined): NavMarkId | null {
  if (from === to) return null;
  if (to === "GoatBot") return "NAV-02";
  if (to !== "Thread") return null;
  if (from === "GoatBot") return "NAV-03";
  if (from === "Home") return "NAV-04";
  return null;
}
