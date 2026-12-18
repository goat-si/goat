// Route screens that load on first navigation. Each loader calls require() with a literal path so
// Metro still bundles the module; its code and imports run when the route first renders instead of at
// app start. Stack.tsx keeps the initial Home screen as a static import.
import { createElement, type ComponentProps, type ComponentType } from "react";
import { deferredScreen } from "./features/layout/deferredRouteScreen";

import { AfterFirstPaint } from "./components/ui/TransitionRows";

// Full-size destinations only. Draft removal guards and content-sized sheet
// measurements must be installed by their very first commit.
function pageScreen<Props extends object>(load: () => ComponentType<Props>) {
  const Screen = deferredScreen(load);
  return function PageScreen(props: Props) {
    return createElement(AfterFirstPaint, {
      insetFallbackTop: true,
      children: createElement(Screen, props),
    });
  };
}

const loadNotesRouteScreen = () =>
  require("./features/notes/NotesRouteScreen") as typeof import("./features/notes/NotesRouteScreen");
export const NotesRouteScreen = pageScreen(() => loadNotesRouteScreen().NotesRouteScreen);
const loadMobileMediaStudioScreen = () => require("./features/media-gen/MobileMediaStudioScreen") as typeof import("./features/media-gen/MobileMediaStudioScreen");
export const MobileMediaStudioScreen = deferredScreen(() => loadMobileMediaStudioScreen().MobileMediaStudioScreen);

const loadArtifactViewerScreen = () =>
  require("./features/artifacts/ArtifactViewerScreen") as typeof import("./features/artifacts/ArtifactViewerScreen");
export const ArtifactViewerScreen = pageScreen(() => loadArtifactViewerScreen().ArtifactViewerScreen);

const loadNoteRouteScreen = () =>
  require("./features/notes/NoteRouteScreen") as typeof import("./features/notes/NoteRouteScreen");
export const NoteRouteScreen = pageScreen(() => loadNoteRouteScreen().NoteRouteScreen);

const loadNoteConflictRouteScreen = () =>
  require("./features/notes/NoteConflictRouteScreen") as typeof import("./features/notes/NoteConflictRouteScreen");
export const NoteConflictRouteScreen = deferredScreen(
  () => loadNoteConflictRouteScreen().NoteConflictRouteScreen,
);

const loadNoteStartWorkRouteScreen = () =>
  require("./features/notes/NoteStartWorkRouteScreen") as typeof import("./features/notes/NoteStartWorkRouteScreen");
export const NoteStartWorkRouteScreen = deferredScreen(
  () => loadNoteStartWorkRouteScreen().NoteStartWorkRouteScreen,
);

// Stack.tsx registers this route only in development. Release builds fold __DEV__ to false, so
// Metro drops the require below and the catalog never ships.
export const ComponentCatalogScreen = deferredScreen(() => {
  if (__DEV__) {
    return (
      require("./features/development/ComponentCatalogScreen") as typeof import("./features/development/ComponentCatalogScreen")
    ).ComponentCatalogScreen;
  }
  throw new Error("The component catalog exists only in development builds.");
});

const loadPullRequestGuideScreen = () =>
  require("./features/pull-requests/guide/PullRequestGuideScreen") as typeof import("./features/pull-requests/guide/PullRequestGuideScreen");
export const PullRequestGuideStopScreen = deferredScreen(
  () => loadPullRequestGuideScreen().PullRequestGuideStopScreen,
);

const loadPullRequestInlineCommentScreen = () =>
  require("./features/pull-requests/PullRequestInlineCommentScreen") as typeof import("./features/pull-requests/PullRequestInlineCommentScreen");
export const PullRequestInlineCommentScreen = deferredScreen(
  () => loadPullRequestInlineCommentScreen().PullRequestInlineCommentScreen,
);

const loadPullRequestDiscussionScreen = () =>
  require("./features/pull-requests/PullRequestDiscussionScreen") as typeof import("./features/pull-requests/PullRequestDiscussionScreen");
export const PullRequestDiscussionScreen = deferredScreen(
  () => loadPullRequestDiscussionScreen().PullRequestDiscussionScreen,
);

const loadPullRequestsRouteScreen = () =>
  require("./features/pull-requests/PullRequestsRouteScreen") as typeof import("./features/pull-requests/PullRequestsRouteScreen");
export const PullRequestsRouteScreen = deferredScreen(
  () => loadPullRequestsRouteScreen().PullRequestsRouteScreen,
);

const loadPullRequestRouteScreen = () =>
  require("./features/pull-requests/PullRequestRouteScreen") as typeof import("./features/pull-requests/PullRequestRouteScreen");
export const PullRequestRouteScreen = deferredScreen(
  () => loadPullRequestRouteScreen().PullRequestRouteScreen,
);
export const PullRequestFileRouteScreen = pageScreen(
  () => loadPullRequestRouteScreen().PullRequestFileRouteScreen,
);

const loadPullRequestFiles = () =>
  require("./features/pull-requests/PullRequestFiles") as typeof import("./features/pull-requests/PullRequestFiles");
export const PullRequestFilesSheet = deferredScreen(
  () => loadPullRequestFiles().PullRequestFilesSheet,
);

const loadPullRequestReviewSheet = () =>
  require("./features/pull-requests/PullRequestReviewSheet") as typeof import("./features/pull-requests/PullRequestReviewSheet");
export const PullRequestReviewSheet = deferredScreen(
  () => loadPullRequestReviewSheet().PullRequestReviewSheet,
);

const loadPullRequestReviewersScreen = () =>
  require("./features/pull-requests/PullRequestReviewersScreen") as typeof import("./features/pull-requests/PullRequestReviewersScreen");
export const PullRequestReviewersScreen = deferredScreen(
  () => loadPullRequestReviewersScreen().PullRequestReviewersScreen,
);

const loadPullRequestLabelsScreen = () =>
  require("./features/pull-requests/PullRequestLabelsScreen") as typeof import("./features/pull-requests/PullRequestLabelsScreen");
export const PullRequestLabelsScreen = deferredScreen(
  () => loadPullRequestLabelsScreen().PullRequestLabelsScreen,
);

const loadPullRequestEditScreen = () =>
  require("./features/pull-requests/PullRequestEditScreen") as typeof import("./features/pull-requests/PullRequestEditScreen");
export const PullRequestEditScreen = deferredScreen(
  () => loadPullRequestEditScreen().PullRequestEditScreen,
);

const loadPullRequestFilterSearchScreen = () =>
  require("./features/pull-requests/PullRequestFilterSearchScreen") as typeof import("./features/pull-requests/PullRequestFilterSearchScreen");
export const PullRequestFilterSearchScreen = deferredScreen(
  () => loadPullRequestFilterSearchScreen().PullRequestFilterSearchScreen,
);

const loadArchivedThreadsRouteScreen = () =>
  require("./features/archive/ArchivedThreadsRouteScreen") as typeof import("./features/archive/ArchivedThreadsRouteScreen");
export const ArchivedThreadsRouteScreen = deferredScreen(
  () => loadArchivedThreadsRouteScreen().ArchivedThreadsRouteScreen,
);

const loadDecisionsRouteScreen = () =>
  require("./features/decisions/DecisionsRouteScreen") as typeof import("./features/decisions/DecisionsRouteScreen");
export const DecisionsRouteScreen = deferredScreen(
  () => loadDecisionsRouteScreen().DecisionsRouteScreen,
);

const loadAttachmentFileScreen = () =>
  require("./features/files/AttachmentFileScreen") as typeof import("./features/files/AttachmentFileScreen");
export const AttachmentFileScreen = deferredScreen(
  () => loadAttachmentFileScreen().AttachmentFileScreen,
);

const loadThreadFilesRouteScreen = () =>
  require("./features/files/ThreadFilesRouteScreen") as typeof import("./features/files/ThreadFilesRouteScreen");
export const ThreadFilesTreeScreen = pageScreen(
  () => loadThreadFilesRouteScreen().ThreadFilesTreeScreen,
);
export const ThreadFileScreen = pageScreen(() => loadThreadFilesRouteScreen().ThreadFileScreen);

const loadReviewCommentComposerSheet = () =>
  require("./features/review/ReviewCommentComposerSheet") as typeof import("./features/review/ReviewCommentComposerSheet");
export const ReviewCommentComposerSheet = deferredScreen(
  () => loadReviewCommentComposerSheet().ReviewCommentComposerSheet,
);

const loadReviewSheet = () =>
  require("./features/review/ReviewSheet") as typeof import("./features/review/ReviewSheet");
export const ReviewSheet = deferredScreen(() => loadReviewSheet().ReviewSheet);

const loadThreadTerminalRouteScreen = () =>
  require("./features/terminal/ThreadTerminalRouteScreen") as typeof import("./features/terminal/ThreadTerminalRouteScreen");
export const ThreadTerminalRouteScreen = deferredScreen(
  () => loadThreadTerminalRouteScreen().ThreadTerminalRouteScreen,
);

const loadDevicePreviewRouteScreen = () =>
  require("./features/devices/DevicePreviewRouteScreen") as typeof import("./features/devices/DevicePreviewRouteScreen");
export const DevicePreviewRouteScreen = deferredScreen(
  () => loadDevicePreviewRouteScreen().DevicePreviewRouteScreen,
);

const loadBrowserPreviewRouteScreen = () =>
  require("./features/browser/BrowserPreviewRouteScreen") as typeof import("./features/browser/BrowserPreviewRouteScreen");
export const BrowserPreviewRouteScreen = deferredScreen(
  () => loadBrowserPreviewRouteScreen().BrowserPreviewRouteScreen,
);

const loadGitBranchesSheet = () =>
  require("./features/threads/git/GitBranchesSheet") as typeof import("./features/threads/git/GitBranchesSheet");
export const GitBranchesSheet = deferredScreen(() => loadGitBranchesSheet().GitBranchesSheet);

const loadGitCommitSheet = () =>
  require("./features/threads/git/GitCommitSheet") as typeof import("./features/threads/git/GitCommitSheet");
export const GitCommitSheet = deferredScreen(() => loadGitCommitSheet().GitCommitSheet);

const loadGitConfirmSheet = () =>
  require("./features/threads/git/GitConfirmSheet") as typeof import("./features/threads/git/GitConfirmSheet");
export const GitConfirmSheet = deferredScreen(() => loadGitConfirmSheet().GitConfirmSheet);

const loadGitOverviewSheet = () =>
  require("./features/threads/git/GitOverviewSheet") as typeof import("./features/threads/git/GitOverviewSheet");
export const GitOverviewSheet = deferredScreen(() => loadGitOverviewSheet().GitOverviewSheet);

const loadThreadPullRequestsSheet = () =>
  require("./features/threads/ThreadPullRequestsSheet") as typeof import("./features/threads/ThreadPullRequestsSheet");
export const ThreadPullRequestsSheet = deferredScreen(
  () => loadThreadPullRequestsSheet().ThreadPullRequestsSheet,
);

const loadThreadAgentsSheet = () =>
  require("./features/threads/ThreadAgentsSheet") as typeof import("./features/threads/ThreadAgentsSheet");
export const ThreadAgentsSheet = deferredScreen(() => loadThreadAgentsSheet().ThreadAgentsSheet);

const loadThreadBackgroundWorkSheet = () =>
  require("./features/threads/ThreadBackgroundWorkSheet") as typeof import("./features/threads/ThreadBackgroundWorkSheet");
export const ThreadBackgroundWorkSheet = deferredScreen(
  () => loadThreadBackgroundWorkSheet().ThreadBackgroundWorkSheet,
);

const loadThreadQueueControl = () =>
  require("./features/threads/ThreadQueueControl") as typeof import("./features/threads/ThreadQueueControl");
export const ThreadQueueSheet = deferredScreen(() => loadThreadQueueControl().ThreadQueueSheet);

const loadFullscreenThreadRouteScreen = () =>
  require("./features/threads/FullscreenThreadRouteScreen") as typeof import("./features/threads/FullscreenThreadRouteScreen");
export const FullscreenThreadRouteScreen = deferredScreen(
  () => loadFullscreenThreadRouteScreen().FullscreenThreadRouteScreen,
);

const loadThreadRouteScreen = () =>
  require("./features/threads/ThreadRouteScreen") as typeof import("./features/threads/ThreadRouteScreen");
export const ThreadRouteScreen = deferredScreen(() => loadThreadRouteScreen().ThreadRouteScreen);

const loadMcpAppFullscreenScreen = () =>
  require("./features/threads/McpAppFullscreenScreen") as typeof import("./features/threads/McpAppFullscreenScreen");
export const McpAppFullscreenScreen = deferredScreen(
  () => loadMcpAppFullscreenScreen().McpAppFullscreenScreen,
);

const loadConnectionsRouteScreen = () =>
  require("./features/connection/ConnectionsRouteScreen") as typeof import("./features/connection/ConnectionsRouteScreen");
export const ConnectionsRouteScreen = deferredScreen(
  () => loadConnectionsRouteScreen().ConnectionsRouteScreen,
);

const loadConnectionsNewRouteScreen = () =>
  require("./features/connection/ConnectionsNewRouteScreen") as typeof import("./features/connection/ConnectionsNewRouteScreen");
export const ConnectionsNewRouteScreen = deferredScreen(
  () => loadConnectionsNewRouteScreen().ConnectionsNewRouteScreen,
);

const loadAddProjectDestinationRoute = () =>
  require("./features/projects/AddProjectDestinationRoute") as typeof import("./features/projects/AddProjectDestinationRoute");
export const AddProjectDestinationRoute = deferredScreen(
  () => loadAddProjectDestinationRoute().AddProjectDestinationRoute,
);

const loadAddProjectLocalRoute = () =>
  require("./features/projects/AddProjectLocalRoute") as typeof import("./features/projects/AddProjectLocalRoute");
export const AddProjectLocalRoute = deferredScreen(
  () => loadAddProjectLocalRoute().AddProjectLocalRoute,
);

const loadAddProjectNewRoute = () =>
  require("./features/projects/AddProjectNewRoute") as typeof import("./features/projects/AddProjectNewRoute");
export const AddProjectNewRoute = deferredScreen(() => loadAddProjectNewRoute().AddProjectNewRoute);

const loadAddProjectRepositoryRoute = () =>
  require("./features/projects/AddProjectRepositoryRoute") as typeof import("./features/projects/AddProjectRepositoryRoute");
export const AddProjectRepositoryRoute = deferredScreen(
  () => loadAddProjectRepositoryRoute().AddProjectRepositoryRoute,
);

const loadAddProjectSourceRoute = () =>
  require("./features/projects/AddProjectSourceRoute") as typeof import("./features/projects/AddProjectSourceRoute");
export const AddProjectSourceRoute = deferredScreen(
  () => loadAddProjectSourceRoute().AddProjectSourceRoute,
);

const loadNewTaskContextPickerScreens = () =>
  require("./features/threads/NewTaskContextPickerScreens") as typeof import("./features/threads/NewTaskContextPickerScreens");
export const NewTaskBranchPickerRouteScreen = deferredScreen(
  () => loadNewTaskContextPickerScreens().NewTaskBranchPickerRouteScreen,
);
export const NewTaskEnvironmentPickerRouteScreen = deferredScreen(
  () => loadNewTaskContextPickerScreens().NewTaskEnvironmentPickerRouteScreen,
);

const loadThreadSettingsSheet = () =>
  require("./features/threads/ThreadSettingsSheet") as typeof import("./features/threads/ThreadSettingsSheet");
export const ExistingThreadModelPickerRouteScreen = pageScreen(
  () => loadThreadSettingsSheet().ExistingThreadModelPickerRouteScreen,
);
export const ExistingThreadSettingsRouteScreen = deferredScreen(
  () => loadThreadSettingsSheet().ExistingThreadSettingsRouteScreen,
);
export const NewTaskModelPickerRouteScreen = pageScreen(
  () => loadThreadSettingsSheet().NewTaskModelPickerRouteScreen,
);
export const NewTaskThreadSettingsRouteScreen = deferredScreen(
  () => loadThreadSettingsSheet().NewTaskThreadSettingsRouteScreen,
);

const loadNewTaskRouteScreen = () =>
  require("./features/threads/NewTaskRouteScreen") as typeof import("./features/threads/NewTaskRouteScreen");
export const NewTaskRouteScreen = pageScreen(() => loadNewTaskRouteScreen().NewTaskRouteScreen);

const loadSettingsNavigationRouteScreen = () =>
  require("./features/settings/SettingsNavigationRouteScreen") as typeof import("./features/settings/SettingsNavigationRouteScreen");
export const SettingsNavigationRouteScreen = pageScreen(
  () => loadSettingsNavigationRouteScreen().SettingsNavigationRouteScreen,
);

const loadSettingsAppearanceRouteScreen = () =>
  require("./features/settings/SettingsAppearanceRouteScreen") as typeof import("./features/settings/SettingsAppearanceRouteScreen");
export const SettingsAppearanceRouteScreen = pageScreen(
  () => loadSettingsAppearanceRouteScreen().SettingsAppearanceRouteScreen,
);

const loadSettingsClientStorageRouteScreen = () =>
  require("./features/settings/SettingsClientStorageRouteScreen") as typeof import("./features/settings/SettingsClientStorageRouteScreen");
export const SettingsClientStorageRouteScreen = pageScreen(
  () => loadSettingsClientStorageRouteScreen().SettingsClientStorageRouteScreen,
);

const loadSettingsDiagnosticsRouteScreen = () =>
  require("./features/diagnostics/SettingsDiagnosticsRouteScreen") as typeof import("./features/diagnostics/SettingsDiagnosticsRouteScreen");
export const SettingsDiagnosticsRouteScreen = pageScreen(
  () => loadSettingsDiagnosticsRouteScreen().SettingsDiagnosticsRouteScreen,
);

const loadSettingsProviderAccountsRouteScreen = () =>
  require("./features/settings/SettingsProviderAccountsRouteScreen") as typeof import("./features/settings/SettingsProviderAccountsRouteScreen");
export const SettingsProviderAccountsRouteScreen = pageScreen(
  () => loadSettingsProviderAccountsRouteScreen().SettingsProviderAccountsRouteScreen,
);

const loadSettingsEnvironmentDetailRouteScreen = () =>
  require("./features/settings/SettingsEnvironmentDetailRouteScreen") as typeof import("./features/settings/SettingsEnvironmentDetailRouteScreen");
export const SettingsEnvironmentDetailRouteScreen = pageScreen(
  () => loadSettingsEnvironmentDetailRouteScreen().SettingsEnvironmentDetailRouteScreen,
);

const loadSettingsEnvironmentsRouteScreen = () =>
  require("./features/settings/SettingsEnvironmentsRouteScreen") as typeof import("./features/settings/SettingsEnvironmentsRouteScreen");
export const SettingsEnvironmentsRouteScreen = pageScreen(
  () => loadSettingsEnvironmentsRouteScreen().SettingsEnvironmentsRouteScreen,
);

const loadSettingsFollowUpRouteScreen = () =>
  require("./features/settings/SettingsFollowUpRouteScreen") as typeof import("./features/settings/SettingsFollowUpRouteScreen");
export const SettingsFollowUpRouteScreen = pageScreen(
  () => loadSettingsFollowUpRouteScreen().SettingsFollowUpRouteScreen,
);

const loadSettingsLanguageRouteScreen = () =>
  require("./features/settings/SettingsLanguageRouteScreen") as typeof import("./features/settings/SettingsLanguageRouteScreen");
export const SettingsLanguageRouteScreen = pageScreen(
  () => loadSettingsLanguageRouteScreen().SettingsLanguageRouteScreen,
);

const loadSettingsServerControlsRouteScreen = () =>
  require("./features/settings/SettingsServerControlsRouteScreen") as typeof import("./features/settings/SettingsServerControlsRouteScreen");
export const SettingsEnvironmentAgentBehaviorRouteScreen = pageScreen(
  () => loadSettingsServerControlsRouteScreen().SettingsEnvironmentAgentBehaviorRouteScreen,
);
export const SettingsEnvironmentMaintenanceRouteScreen = pageScreen(
  () => loadSettingsServerControlsRouteScreen().SettingsEnvironmentMaintenanceRouteScreen,
);
export const SettingsEnvironmentNewThreadsRouteScreen = pageScreen(
  () => loadSettingsServerControlsRouteScreen().SettingsEnvironmentNewThreadsRouteScreen,
);
export const SettingsEnvironmentSourceControlRouteScreen = pageScreen(
  () => loadSettingsServerControlsRouteScreen().SettingsEnvironmentSourceControlRouteScreen,
);

const loadSettingsScheduledTasksRouteScreen = () =>
  require("./features/settings/SettingsScheduledTasksRouteScreen") as typeof import("./features/settings/SettingsScheduledTasksRouteScreen");
export const SettingsScheduledTasksRouteScreen = deferredScreen(
  () => loadSettingsScheduledTasksRouteScreen().SettingsScheduledTasksRouteScreen,
);
export const SettingsScheduledTaskNewRouteScreen = deferredScreen(
  () => loadSettingsScheduledTasksRouteScreen().SettingsScheduledTaskNewRouteScreen,
);
export const SettingsScheduledTaskEditRouteScreen = deferredScreen(
  () => loadSettingsScheduledTasksRouteScreen().SettingsScheduledTaskEditRouteScreen,
);

const loadScheduledTaskPickerScreens = () =>
  require("./features/settings/ScheduledTaskPickerScreens") as typeof import("./features/settings/ScheduledTaskPickerScreens");
export const ScheduledTaskModelPickerRouteScreen = deferredScreen(
  () => loadScheduledTaskPickerScreens().ScheduledTaskModelPickerRouteScreen,
);
export const ScheduledTaskBranchPickerRouteScreen = deferredScreen(
  () => loadScheduledTaskPickerScreens().ScheduledTaskBranchPickerRouteScreen,
);

const loadSettingsKeyboardRouteScreen = () =>
  require("./features/settings/SettingsKeyboardRouteScreen") as typeof import("./features/settings/SettingsKeyboardRouteScreen");
export const SettingsKeyboardRouteScreen = pageScreen(
  () => loadSettingsKeyboardRouteScreen().SettingsKeyboardRouteScreen,
);

const loadSettingsLegalRouteScreen = () =>
  require("./features/settings/SettingsLegalRouteScreen") as typeof import("./features/settings/SettingsLegalRouteScreen");
export const SettingsLegalRouteScreen = pageScreen(
  () => loadSettingsLegalRouteScreen().SettingsLegalRouteScreen,
);

const loadSettingsMicrophoneRouteScreen = () =>
  require("./features/settings/SettingsMicrophoneRouteScreen") as typeof import("./features/settings/SettingsMicrophoneRouteScreen");
export const SettingsMicrophoneRouteScreen = pageScreen(
  () => loadSettingsMicrophoneRouteScreen().SettingsMicrophoneRouteScreen,
);

const loadSettingsOpenSourceLicensesRouteScreen = () =>
  require("./features/settings/SettingsOpenSourceLicensesRouteScreen") as typeof import("./features/settings/SettingsOpenSourceLicensesRouteScreen");
export const SettingsOpenSourceLicenseRouteScreen = pageScreen(
  () => loadSettingsOpenSourceLicensesRouteScreen().SettingsOpenSourceLicenseRouteScreen,
);
export const SettingsOpenSourceLicensesRouteScreen = pageScreen(
  () => loadSettingsOpenSourceLicensesRouteScreen().SettingsOpenSourceLicensesRouteScreen,
);

const loadSettingsProjectGroupingRouteScreen = () =>
  require("./features/settings/SettingsProjectGroupingRouteScreen") as typeof import("./features/settings/SettingsProjectGroupingRouteScreen");
export const SettingsProjectGroupingRouteScreen = pageScreen(
  () => loadSettingsProjectGroupingRouteScreen().SettingsProjectGroupingRouteScreen,
);

const loadSettingsProjectOverviewRouteScreen = () =>
  require("./features/settings/SettingsProjectOverviewRouteScreen") as typeof import("./features/settings/SettingsProjectOverviewRouteScreen");
export const SettingsProjectOverviewRouteScreen = pageScreen(
  () => loadSettingsProjectOverviewRouteScreen().SettingsProjectOverviewRouteScreen,
);

const loadUsageLimitsPooled = () =>
  require("./features/usage/UsageLimitsPooled") as typeof import("./features/usage/UsageLimitsPooled");
export const UsageLimitAccountScreen = deferredScreen(
  () => loadUsageLimitsPooled().UsageLimitAccountScreen,
);

const loadUsageRouteScreen = () =>
  require("./features/usage/UsageRouteScreen") as typeof import("./features/usage/UsageRouteScreen");
export const UsageRouteScreen = pageScreen(() => loadUsageRouteScreen().UsageRouteScreen);

const loadSettingsAboutRouteScreen = () =>
  require("./features/settings/SettingsAboutRouteScreen") as typeof import("./features/settings/SettingsAboutRouteScreen");
export const SettingsAboutRouteScreen = pageScreen(
  () => loadSettingsAboutRouteScreen().SettingsAboutRouteScreen,
);

const loadSettingsNotificationsRouteScreen = () =>
  require("./features/settings/SettingsNotificationsRouteScreen") as typeof import("./features/settings/SettingsNotificationsRouteScreen");
export const SettingsNotificationsRouteScreen = pageScreen(
  () => loadSettingsNotificationsRouteScreen().SettingsNotificationsRouteScreen,
);

const loadGoatBotRouteScreen = () =>
  require("./features/goat-bot/GoatBotRouteScreen") as typeof import("./features/goat-bot/GoatBotRouteScreen");
// Compose the two features here so the bot screen never imports Inbox or its navigation tree, and
// hand it the route warmup hold so it never imports this shell module.
const BotQuestions = deferredScreen(() => loadDecisionsRouteScreen().MobileBotQuestions);
type BotRouteProps = ComponentProps<ReturnType<typeof loadGoatBotRouteScreen>["GoatBotRouteScreen"]>;
const BotPage = deferredScreen(() => loadGoatBotRouteScreen().GoatBotRouteScreen);
export function GoatBotRouteScreen(props: Omit<BotRouteProps, "questionCards" | "holdRouteWarmups">) {
  return createElement(BotPage, {
    ...props,
    questionCards: BotQuestions,
    holdRouteWarmups: holdRoutePreloads,
  });
}

/** The routes a workspace list row opens, which run their modules ahead of the first tap. */
export type ConversationRouteName = "Thread" | "GoatBot";

/** Lightweight, webview-free detail route groups warmed in idle time once a conversation opens. */
export type DetailRouteGroup = "thread" | "goat-bot";

/**
 * Runs a conversation route's module now, so its first tap renders without evaluating it.
 * Metro runs each module once; a later call, or the route's own first render, reuses it.
 */
export function preloadConversationRouteScreen(name: ConversationRouteName): void {
  if (name === "Thread") loadThreadRouteScreen();
  else loadGoatBotRouteScreen().preloadNativeChatFeed?.();
}

/**
 * Warms webview-free, lazy-native-free detail sub-screens linked from Thread or GOAT Bot in idle
 * time. Heavy WebView/video routes (Files, Note, Decisions, BrowserPreview, DevicePreview) stay
 * strictly on-demand so opening a conversation never eagerly evaluates `react-native-webview` or
 * `expo-video`.
 */
export function preloadDetailRouteGroup(group: DetailRouteGroup): void {
  if (group === "thread") {
    loadReviewSheet();
    loadThreadTerminalRouteScreen();
    return;
  }
  loadNotesRouteScreen();
}

type IdleRequest = (run: () => void) => unknown;

// Idle warmups evaluate whole route module graphs on the JS thread; one that starts runs to the
// end. Screens that need that thread first (Bot Home waiting for its roster, a chat whose history
// is still arriving) hold them. Navigation and a route's own first render never wait here.
let routePreloadHolds = 0;
const parkedRoutePreloads = new Set<() => void>();

/** Parks idle route warmups until every hold is released; releasing twice does nothing. */
export function holdRoutePreloads(): () => void {
  routePreloadHolds++;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    if (--routePreloadHolds !== 0) return;
    const resume = [...parkedRoutePreloads];
    parkedRoutePreloads.clear();
    for (const schedule of resume) schedule();
  };
}

/** Keeps `schedule` for the last release while a hold is active; false when it may run now. */
export function parkWhileRoutePreloadsHeld(schedule: () => void): boolean {
  if (routePreloadHolds === 0) return false;
  parkedRoutePreloads.add(schedule);
  return true;
}

const preloadedDetailGroups = new Set<DetailRouteGroup>();
const scheduledDetailGroups = new Set<DetailRouteGroup>();

/**
 * Schedules a one-shot idle warmup of a lightweight detail route group so subsequent navigation
 * from Thread or GOAT Bot into Review, Terminal, or Notes avoids a cold synchronous require stall.
 */
export function scheduleDetailRouteGroupPreload(
  group: DetailRouteGroup,
  requestIdle: IdleRequest | null = typeof requestIdleCallback === "function"
    ? (run) => requestIdleCallback(run)
    : null,
  preload: (target: DetailRouteGroup) => void = preloadDetailRouteGroup,
): void {
  if (requestIdle === null) return;
  if (preloadedDetailGroups.has(group) || scheduledDetailGroups.has(group)) return;
  scheduledDetailGroups.add(group);
  const schedule = () => requestIdle(() => {
    if (parkWhileRoutePreloadsHeld(schedule)) return;
    scheduledDetailGroups.delete(group);
    if (preloadedDetailGroups.has(group)) return;
    preloadedDetailGroups.add(group);
    try {
      preload(group);
    } catch {
      // Metro retains module load errors and rethrows them inside the route's error boundary;
      // throwing inside an idle callback would crash the app.
    }
  });
  if (!parkWhileRoutePreloadsHeld(schedule)) schedule();
}

/** Test seam: clears scheduled and completed detail preload groups and every route preload hold. */
export function resetDetailRoutePreloadsForTests(): void {
  preloadedDetailGroups.clear();
  scheduledDetailGroups.clear();
  routePreloadHolds = 0;
  parkedRoutePreloads.clear();
}

const loadSettingsRouteScreen = () =>
  require("./features/settings/SettingsRouteScreen") as typeof import("./features/settings/SettingsRouteScreen");
export const SettingsRouteScreen = pageScreen(
  () => loadSettingsRouteScreen().SettingsRouteScreen,
);

const loadSettingsThreadsRouteScreen = () =>
  require("./features/settings/SettingsThreadsRouteScreen") as typeof import("./features/settings/SettingsThreadsRouteScreen");
export const SettingsThreadsRouteScreen = pageScreen(
  () => loadSettingsThreadsRouteScreen().SettingsThreadsRouteScreen,
);
