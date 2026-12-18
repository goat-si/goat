import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vite-plus/test";

// Permanent 103-route iOS V5 sibling-header top-inset contract gate (Wave 4C).
// In iOS V5 (`native/createV5StackNavigator.ios.tsx:255-272`), `<V5StackHeader>` and
// `<NativeColumnContent>` are siblings even when `headerTransparent: false` (`SOLID_HEADER_OPTIONS`).
// Every registered route in `Stack.tsx` (95; 94 release + 1 dev-only ComponentCatalog) and
// `features/settings/goat-settings-screens.ts` (8) — 103 total — must declare and satisfy a single
// top-inset owner on iOS without double-padding safe routes or Android.

const SRC_ROOT = path.resolve(import.meta.dirname, "..");

function readSource(relativePath: string): string {
  return fs.readFileSync(path.join(SRC_ROOT, relativePath), "utf8");
}

function extractRouteDeclarations(
  relativePath: string,
): Map<string, { readonly screenExpr: string; readonly block: string }> {
  const src = readSource(relativePath);
  const found = new Map<string, { readonly screenExpr: string; readonly block: string }>();
  const re =
    /^\s+([A-Z][A-Za-z0-9_]*):\s*createNativeStackScreen\(\{([\s\S]*?)^\s+\}\),/gm;
  for (const match of src.matchAll(re)) {
    const routeName = match[1]!;
    const block = match[2]!;
    const screenMatch = /screen:\s*([A-Za-z0-9_.]+)/.exec(block);
    if (screenMatch) {
      found.set(routeName, { screenExpr: screenMatch[1]!, block });
    }
  }
  return found;
}

function extractDeferredExports(): Map<string, string> {
  const src = readSource("deferred-route-screens.ts");
  const loaders = new Map<string, string>();
  for (const m of src.matchAll(
    /const\s+(load[A-Za-z0-9_]+)\s*=\s*\(\)\s*=>\s*require\("([^"]+)"\)/g,
  )) {
    loaders.set(m[1]!, m[2]!.replace(/^\.\//, ""));
  }
  const map = new Map<string, string>();
  const exportRe = /export const ([A-Za-z0-9_]+)\s*=([\s\S]*?)(?=\n(?:const |export const |$))/g;
  for (const match of src.matchAll(exportRe)) {
    const name = match[1]!;
    const body = match[2]!;
    const inlineReq = /require\("([^"]+)"\)/.exec(body);
    if (inlineReq) {
      map.set(name, inlineReq[1]!.replace(/^\.\//, ""));
      continue;
    }
    const loaderRef = /(load[A-Za-z0-9_]+)\(\)/.exec(body);
    if (loaderRef && loaders.has(loaderRef[1]!)) {
      map.set(name, loaders.get(loaderRef[1]!)!);
    }
  }
  // Also bind `export function FooRouteScreen` wrappers backed by `loadFooRouteScreen`.
  for (const fnMatch of src.matchAll(/export function ([A-Za-z0-9_]+)\b/g)) {
    const fnName = fnMatch[1]!;
    const loaderName = `load${fnName}`;
    if (!map.has(fnName) && loaders.has(loaderName)) {
      map.set(fnName, loaders.get(loaderName)!);
    }
  }
  return map;
}

type TopInsetOwnerKind =
  | "single-scroll-automatic"
  | "fixed-top-or-composite"
  | "overlap-aware-feed"
  | "no-native-header";

interface RouteContract {
  readonly kind: TopInsetOwnerKind;
  readonly files: readonly string[];
  readonly devOnly?: boolean;
}

const ROUTE_TOP_INSET_MANIFEST: Record<string, RouteContract> = {
  // --- Settings (Stack.tsx: 33 routes) ---
  Settings: { kind: "single-scroll-automatic", files: ["features/settings/SettingsRouteScreen.tsx"] },
  SettingsEnvironments: { kind: "single-scroll-automatic", files: ["features/settings/SettingsEnvironmentsRouteScreen.tsx"] },
  SettingsEnvironmentDetail: { kind: "single-scroll-automatic", files: ["features/settings/SettingsEnvironmentDetailRouteScreen.tsx"] },
  SettingsEnvironmentNewThreads: { kind: "single-scroll-automatic", files: ["features/settings/SettingsServerControlsRouteScreen.tsx"] },
  SettingsEnvironmentSourceControl: { kind: "single-scroll-automatic", files: ["features/settings/SettingsServerControlsRouteScreen.tsx"] },
  SettingsEnvironmentAgentBehavior: { kind: "single-scroll-automatic", files: ["features/settings/SettingsServerControlsRouteScreen.tsx"] },
  SettingsProviderAccounts: { kind: "single-scroll-automatic", files: ["features/settings/SettingsProviderAccountsRouteScreen.tsx"] },
  SettingsEnvironmentMaintenance: { kind: "single-scroll-automatic", files: ["features/settings/SettingsServerControlsRouteScreen.tsx"] },
  SettingsNotifications: { kind: "single-scroll-automatic", files: ["features/settings/SettingsNotificationsRouteScreen.tsx"] },
  SettingsThreads: { kind: "single-scroll-automatic", files: ["features/settings/SettingsThreadsRouteScreen.tsx"] },
  SettingsAbout: { kind: "single-scroll-automatic", files: ["features/settings/SettingsAboutRouteScreen.tsx"] },
  SettingsEnvironmentNew: { kind: "single-scroll-automatic", files: ["features/connection/ConnectionsNewRouteScreen.tsx"] },
  SettingsArchive: { kind: "single-scroll-automatic", files: ["features/archive/ArchivedThreadsRouteScreen.tsx", "features/archive/ArchivedThreadsScreen.tsx"] },
  SettingsNavigation: { kind: "single-scroll-automatic", files: ["features/settings/SettingsNavigationRouteScreen.tsx"] },
  SettingsAppearance: { kind: "single-scroll-automatic", files: ["features/settings/SettingsAppearanceRouteScreen.tsx"] },
  SettingsProjectGrouping: { kind: "single-scroll-automatic", files: ["features/settings/SettingsProjectGroupingRouteScreen.tsx"] },
  SettingsOrganization: { kind: "single-scroll-automatic", files: ["features/settings/SettingsProjectGroupingRouteScreen.tsx"] },
  SettingsLanguage: { kind: "single-scroll-automatic", files: ["features/settings/SettingsLanguageRouteScreen.tsx"] },
  SettingsProjectOverview: { kind: "single-scroll-automatic", files: ["features/settings/SettingsProjectOverviewRouteScreen.tsx"] },
  SettingsKeyboard: { kind: "single-scroll-automatic", files: ["features/settings/SettingsKeyboardRouteScreen.tsx"] },
  SettingsMicrophone: { kind: "single-scroll-automatic", files: ["features/settings/SettingsMicrophoneRouteScreen.tsx"] },
  SettingsFollowUp: { kind: "single-scroll-automatic", files: ["features/settings/SettingsFollowUpRouteScreen.tsx"] },
  SettingsScheduledTasks: { kind: "single-scroll-automatic", files: ["features/settings/SettingsScheduledTasksRouteScreen.tsx"] },
  SettingsScheduledTaskNew: { kind: "single-scroll-automatic", files: ["features/settings/SettingsScheduledTasksRouteScreen.tsx"] },
  SettingsScheduledTaskEdit: { kind: "single-scroll-automatic", files: ["features/settings/SettingsScheduledTasksRouteScreen.tsx"] },
  SettingsScheduledTaskBranch: { kind: "single-scroll-automatic", files: ["features/settings/ScheduledTaskPickerScreens.tsx"] },
  SettingsScheduledTaskModel: { kind: "no-native-header", files: ["features/settings/ScheduledTaskPickerScreens.tsx", "features/threads/ThreadSettingsSheet.tsx"] },
  SettingsClientStorage: { kind: "single-scroll-automatic", files: ["features/settings/SettingsClientStorageRouteScreen.tsx"] },
  SettingsDiagnostics: { kind: "single-scroll-automatic", files: ["features/diagnostics/SettingsDiagnosticsRouteScreen.tsx"] },
  SettingsUsageAccount: { kind: "single-scroll-automatic", files: ["features/usage/UsageLimitsPooled.tsx"] },
  SettingsOpenSourceLicenses: { kind: "single-scroll-automatic", files: ["features/settings/SettingsOpenSourceLicensesRouteScreen.tsx"] },
  SettingsOpenSourceLicense: { kind: "single-scroll-automatic", files: ["features/settings/SettingsOpenSourceLicensesRouteScreen.tsx"] },
  SettingsUsage: { kind: "single-scroll-automatic", files: ["features/usage/UsageRouteScreen.tsx"] },

  // --- GOAT Settings (goat-settings-screens.ts: 8 routes) ---
  SettingsAccount: { kind: "single-scroll-automatic", files: ["features/settings/SettingsAccountRouteScreen.tsx"] },
  SettingsAccountDelete: { kind: "single-scroll-automatic", files: ["features/settings/SettingsAccountDeleteRouteScreen.tsx"] },
  SettingsMemory: { kind: "single-scroll-automatic", files: ["features/settings/SettingsMemoryRouteScreen.tsx", "features/settings/MemoryV2Screen.tsx"] },
  SettingsGoatBot: { kind: "single-scroll-automatic", files: ["features/settings/SettingsGoatBotRouteScreen.tsx"] },
  SettingsChannels: { kind: "single-scroll-automatic", files: ["features/settings/SettingsChannelsRouteScreen.tsx"] },
  SettingsConnectors: { kind: "single-scroll-automatic", files: ["features/settings/SettingsConnectorsRouteScreen.tsx"] },
  SettingsHubNodes: { kind: "single-scroll-automatic", files: ["features/settings/SettingsHubNodesRouteScreen.tsx"] },
  SettingsDecisionInbox: { kind: "single-scroll-automatic", files: ["features/settings/SettingsDecisionInboxRouteScreen.tsx"] },

  // --- Root, Workspace & Dev (Stack.tsx) ---
  ComponentCatalog: { kind: "single-scroll-automatic", files: ["features/development/ComponentCatalogScreen.tsx"], devOnly: true },
  Home: { kind: "overlap-aware-feed", files: ["features/workspace/WorkspaceRootScreen.tsx", "features/home/HomeScreen.tsx"] },
  ArtifactViewer: { kind: "single-scroll-automatic", files: ["features/artifacts/ArtifactViewerScreen.tsx", "features/artifacts/ArtifactsBrowser.tsx"] },
  MediaStudio: { kind: "fixed-top-or-composite", files: ["features/media-gen/MobileMediaStudioScreen.tsx"] },
  Notes: { kind: "single-scroll-automatic", files: ["features/notes/NotesRouteScreen.tsx"] },
  Note: { kind: "single-scroll-automatic", files: ["features/notes/NoteRouteScreen.tsx"] },
  NoteConflict: { kind: "single-scroll-automatic", files: ["features/notes/NoteConflictRouteScreen.tsx"] },
  NoteStartWork: { kind: "single-scroll-automatic", files: ["features/notes/NoteStartWorkRouteScreen.tsx"] },
  Decisions: { kind: "single-scroll-automatic", files: ["features/decisions/DecisionsRouteScreen.tsx"] },

  // --- Pull Requests ---
  PullRequests: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestsRouteScreen.tsx", "features/pull-requests/PullRequestsScreen.tsx"] },
  PullRequest: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestRouteScreen.tsx"] },
  PullRequestGuideStop: { kind: "single-scroll-automatic", files: ["features/pull-requests/guide/PullRequestGuideScreen.tsx"] },
  PullRequestFile: { kind: "fixed-top-or-composite", files: ["features/pull-requests/PullRequestRouteScreen.tsx"] },
  PullRequestFiles: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestFiles.tsx"] },
  PullRequestReviewers: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestReviewersScreen.tsx"] },
  PullRequestLabels: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestLabelsScreen.tsx"] },
  PullRequestFilterSearch: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestFilterSearchScreen.tsx"] },
  PullRequestDiscussion: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestDiscussionScreen.tsx"] },
  PullRequestInlineComment: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestInlineCommentScreen.tsx"] },
  PullRequestReview: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestReviewSheet.tsx"] },
  PullRequestEdit: { kind: "single-scroll-automatic", files: ["features/pull-requests/PullRequestEditScreen.tsx", "features/pull-requests/PullRequestSheetContent.tsx"] },

  // --- Conversations, New Task & Add Project ---
  GoatBot: { kind: "overlap-aware-feed", files: ["features/goat-bot/GoatBotRouteScreen.tsx", "features/goat-bot/GoatBotScreen.tsx"] },
  Thread: { kind: "overlap-aware-feed", files: ["features/threads/ThreadRouteScreen.tsx", "features/threads/ThreadDetailScreen.tsx", "features/threads/ThreadFeed.tsx", "features/threads/thread-route-fallback.tsx", "features/threads/NewTaskDraftRouteScreen.tsx"] },
  NewTaskProject: { kind: "single-scroll-automatic", files: ["features/threads/NewTaskRouteScreen.tsx"] },
  NewTaskEnvironment: { kind: "single-scroll-automatic", files: ["features/threads/NewTaskContextPickerScreens.tsx"] },
  NewTaskBranch: { kind: "single-scroll-automatic", files: ["features/threads/NewTaskContextPickerScreens.tsx"] },
  AddProject: { kind: "single-scroll-automatic", files: ["features/projects/AddProjectSourceRoute.tsx", "features/projects/AddProjectScreen.tsx"] },
  AddProjectRepository: { kind: "single-scroll-automatic", files: ["features/projects/AddProjectRepositoryRoute.tsx", "features/projects/AddProjectScreen.tsx"] },
  AddProjectDestination: { kind: "single-scroll-automatic", files: ["features/projects/AddProjectDestinationRoute.tsx", "features/projects/AddProjectScreen.tsx"] },
  AddProjectLocal: { kind: "single-scroll-automatic", files: ["features/projects/AddProjectLocalRoute.tsx", "features/projects/AddProjectScreen.tsx"] },
  AddProjectNew: { kind: "single-scroll-automatic", files: ["features/projects/AddProjectNewRoute.tsx", "features/projects/AddProjectScreen.tsx"] },

  // --- Files, Attachments, Terminal, Previews & Sheets ---
  NewTaskFiles: { kind: "single-scroll-automatic", files: ["features/files/ThreadFilesRouteScreen.tsx", "features/files/FileTreeBrowser.tsx"] },
  NewTaskFile: { kind: "fixed-top-or-composite", files: ["features/files/ThreadFilesRouteScreen.tsx", "features/files/ThreadFilesHeaders.tsx"] },
  NewTaskAttachment: { kind: "fixed-top-or-composite", files: ["features/files/AttachmentFileScreen.tsx", "features/files/ZipArchiveView.tsx", "features/files/AttachmentDocumentBody.tsx"] },
  NewTaskThreadSettings: { kind: "no-native-header", files: ["features/threads/ThreadSettingsSheet.tsx"] },
  NewTaskModelPicker: { kind: "single-scroll-automatic", files: ["features/threads/ThreadSettingsSheet.tsx"] },
  ThreadTerminal: { kind: "fixed-top-or-composite", files: ["features/terminal/ThreadTerminalRouteScreen.tsx"] },
  ThreadInspectorFullscreen: { kind: "overlap-aware-feed", files: ["features/threads/FullscreenThreadRouteScreen.tsx", "features/threads/ThreadRouteScreen.tsx"] },
  ThreadDevicePreview: { kind: "no-native-header", files: ["features/devices/DevicePreviewRouteScreen.tsx"] },
  ThreadBrowserPreview: { kind: "no-native-header", files: ["features/browser/BrowserPreviewRouteScreen.tsx"] },
  ThreadReview: { kind: "single-scroll-automatic", files: ["features/review/ReviewSheet.tsx"] },
  ThreadReviewComment: { kind: "no-native-header", files: ["features/review/ReviewCommentComposerSheet.tsx"] },
  ProjectFiles: { kind: "single-scroll-automatic", files: ["features/files/ThreadFilesRouteScreen.tsx", "features/files/FileTreeBrowser.tsx"] },
  ThreadFiles: { kind: "single-scroll-automatic", files: ["features/files/ThreadFilesRouteScreen.tsx", "features/files/FileTreeBrowser.tsx"] },
  ThreadFile: { kind: "fixed-top-or-composite", files: ["features/files/ThreadFilesRouteScreen.tsx", "features/files/ThreadFilesHeaders.tsx"] },
  ThreadMcpApp: { kind: "no-native-header", files: ["features/threads/McpAppFullscreenScreen.tsx"] },
  ThreadAttachment: { kind: "fixed-top-or-composite", files: ["features/files/AttachmentFileScreen.tsx", "features/files/ZipArchiveView.tsx", "features/files/AttachmentDocumentBody.tsx"] },
  ThreadSettingsSheet: { kind: "no-native-header", files: ["features/threads/ThreadSettingsSheet.tsx"] },
  ThreadModelPicker: { kind: "single-scroll-automatic", files: ["features/threads/ThreadSettingsSheet.tsx"] },
  ThreadQueue: { kind: "no-native-header", files: ["features/threads/ThreadQueueControl.tsx"] },
  ThreadBackgroundWork: { kind: "no-native-header", files: ["features/threads/ThreadBackgroundWorkSheet.tsx"] },
  ThreadAgents: { kind: "no-native-header", files: ["features/threads/ThreadAgentsSheet.tsx"] },
  GitOverview: { kind: "single-scroll-automatic", files: ["features/threads/git/GitOverviewSheet.tsx"] },
  ThreadPullRequests: { kind: "single-scroll-automatic", files: ["features/threads/ThreadPullRequestsSheet.tsx"] },
  GitCommit: { kind: "single-scroll-automatic", files: ["features/threads/git/GitCommitSheet.tsx"] },
  GitBranches: { kind: "single-scroll-automatic", files: ["features/threads/git/GitBranchesSheet.tsx"] },
  GitConfirm: { kind: "no-native-header", files: ["features/threads/git/GitConfirmSheet.tsx"] },

  // --- Legal, Pairing & Fallback ---
  SettingsLegal: { kind: "fixed-top-or-composite", files: ["features/settings/SettingsLegalRouteScreen.tsx", "features/settings/components/SettingsLegalDocumentRouteScreen.tsx"] },
  Connections: { kind: "single-scroll-automatic", files: ["features/connection/ConnectionsRouteScreen.tsx"] },
  ConnectionsNew: { kind: "single-scroll-automatic", files: ["features/connection/ConnectionsNewRouteScreen.tsx"] },
  Pair: { kind: "single-scroll-automatic", files: ["features/connection/ConnectionsNewRouteScreen.tsx"] },
  NotFound: { kind: "single-scroll-automatic", files: ["Stack.tsx"] },
};

describe("iOS V5 native-header top-inset 103-route contract gate", () => {
  it("exhaustively covers all 103 registered routes (95 Stack.tsx + 8 goat-settings-screens.ts)", () => {
    const stackRoutes = extractRouteDeclarations("Stack.tsx");
    const goatSettingsRoutes = extractRouteDeclarations("features/settings/goat-settings-screens.ts");
    expect(stackRoutes.size).toBe(95);
    expect(goatSettingsRoutes.size).toBe(8);

    const registered = new Set([...stackRoutes.keys(), ...goatSettingsRoutes.keys()]);
    const manifested = new Set(Object.keys(ROUTE_TOP_INSET_MANIFEST));
    const releaseCount = Object.values(ROUTE_TOP_INSET_MANIFEST).filter((c) => !c.devOnly).length;
    expect(registered.size).toBe(103);
    expect(releaseCount).toBe(102);
    expect([...registered].sort()).toEqual([...manifested].sort());
  });

  it("verifies every route's actual screen binding, header classification, and top-inset ownership contract", () => {
    const stackRoutes = extractRouteDeclarations("Stack.tsx");
    const goatSettingsRoutes = extractRouteDeclarations("features/settings/goat-settings-screens.ts");
    const allRoutes = new Map([...stackRoutes, ...goatSettingsRoutes]);
    const deferredExports = extractDeferredExports();
    const violations: string[] = [];

    for (const [routeName, contract] of Object.entries(ROUTE_TOP_INSET_MANIFEST)) {
      const decl = allRoutes.get(routeName);
      if (!decl) {
        violations.push(`${routeName}: missing route declaration`);
        continue;
      }

      // Bind the registered `screen: Deferred.<Name>` symbol to its real target module so
      // swapping a route's screen component cannot bypass this contract gate.
      if (decl.screenExpr.startsWith("Deferred.")) {
        const exportName = decl.screenExpr.slice("Deferred.".length);
        const targetStem = deferredExports.get(exportName);
        if (!targetStem) {
          violations.push(`${routeName}: unknown deferred export ${decl.screenExpr}`);
        } else {
          const matchesManifestFile = contract.files.some(
            (file) => file.replace(/\.(ts|tsx)$/, "") === targetStem,
          );
          if (!matchesManifestFile) {
            violations.push(
              `${routeName}: registered screen ${decl.screenExpr} resolves to ${targetStem}, not in manifest [${contract.files.join(", ")}]`,
            );
          }
        }
      }

      const sources = contract.files.map((file) => {
        const full = path.join(SRC_ROOT, file);
        if (!fs.existsSync(full)) {
          violations.push(`${routeName}: missing file ${file}`);
          return "";
        }
        return fs.readFileSync(full, "utf8");
      });
      const combined = sources.join("\n");

      if (contract.kind === "no-native-header") {
        const hidesNativeHeader =
          /headerShown:\s*false|THREAD_TRAITS_SHEET_OPTIONS/.test(decl.block) ||
          /headerShown:\s*false/.test(combined) ||
          (/ANDROID_FORM_SHEET_OPTIONS/.test(decl.block) && !/<AppBar\b/.test(combined));
        if (!hidesNativeHeader) {
          violations.push(
            `${routeName}: classified as no-native-header but does not hide the iOS native header`,
          );
        }
      } else if (contract.kind === "single-scroll-automatic") {
        const hasAutomaticOwner =
          /ScreenScrollView|contentInsetAdjustmentBehavior=\{?[^}>]*"automatic"|PullRequestSheetContent|AddProject|PickerScreen|ThreadSettingsPickerScreen|Sheet\b|SettingsServerControls/.test(
            combined,
          );
        if (!hasAutomaticOwner) {
          violations.push(`${routeName}: missing single-scroll automatic top-inset owner`);
        }
      } else if (contract.kind === "fixed-top-or-composite") {
        const hasActiveNativeTopInset =
          /<NativeHeaderTopInset(?![^>]*enabled=\{false\})/.test(combined) ||
          /FileHeader/.test(combined);
        if (!hasActiveNativeTopInset) {
          violations.push(`${routeName}: missing active fixed-top/composite NativeHeaderTopInset owner`);
        }
      } else if (contract.kind === "overlap-aware-feed") {
        const hasOverlapMechanism =
          /usesAutomaticContentInsets|HeaderHeightContext|contentInsetAdjustmentBehavior/.test(combined);
        if (!hasOverlapMechanism) {
          violations.push(`${routeName}: missing overlap-aware feed top-inset owner`);
        }
      }
    }
    expect(violations).toEqual([]);
  });

  it("guards all Wave 4C confirmed P1 screens against native-header top-clipping regressions", () => {
    // Artifacts: ArtifactViewerScreen + ArtifactsBrowser
    const artifactViewer = readSource("features/artifacts/ArtifactViewerScreen.tsx");
    expect(artifactViewer).toContain("<NativeHeaderTopInset");
    const artifactsBrowser = readSource("features/artifacts/ArtifactsBrowser.tsx");
    expect(artifactsBrowser).toContain("NativeScrollView");
    expect(artifactsBrowser).toContain('contentInsetAdjustmentBehavior={props.useNativeHeader ? "automatic" : "never"}');
    expect(artifactsBrowser).toContain("<NativeHeaderTopInset");

    // Media Studio: top inset once, inner LegendList never, and modals kept OUTSIDE the zeroed safe-area wrapper
    const mediaStudio = readSource("features/media-gen/MobileMediaStudioScreen.tsx");
    expect(mediaStudio).toContain("<NativeHeaderTopInset");
    expect(mediaStudio).toContain('contentInsetAdjustmentBehavior="never"');
    const lastInsetClose = mediaStudio.lastIndexOf("</NativeHeaderTopInset>");
    expect(mediaStudio.indexOf("<MobileMediaProvidersSheet")).toBeGreaterThan(lastInsetClose);
    expect(mediaStudio.indexOf("<MobileMediaViewer")).toBeGreaterThan(lastInsetClose);

    // Files & Previews: mode bar, ZIP entry, partial file banner, WebView error, JS source view
    const attachmentFile = readSource("features/files/AttachmentFileScreen.tsx");
    expect(attachmentFile).toContain("<NativeHeaderTopInset enabled={showSwitch}");
    expect(attachmentFile).toContain("topInsetHandled={Platform.OS === \"ios\" && showSwitch}");

    const zipArchive = readSource("features/files/ZipArchiveView.tsx");
    expect(zipArchive).toContain("<NativeHeaderTopInset enabled={Boolean(showSwitch && text)}");
    expect(zipArchive).toContain("NativeScrollView");

    const attachmentBody = readSource("features/files/AttachmentDocumentBody.tsx");
    expect(attachmentBody).toContain("<NativeHeaderTopInset enabled={wrapTruncated}");
    expect(attachmentBody).toContain("headerInsetTop={innerTopHandled ? 0 : undefined}");
    expect(attachmentBody).toContain("topInsetHandled={parentHandled}");

    const sourceSurface = readSource("features/files/SourceFileSurface.tsx");
    expect(sourceSurface).toContain("props.headerInsetTop !== 0");

    const htmlRenderWebView = readSource("features/threads/HtmlRenderWebView.tsx");
    expect(htmlRenderWebView).toContain('props.nested || props.topInsetHandled ? "never" : "automatic"');

    const webPreview = readSource("features/files/WorkspaceFileWebPreview.tsx");
    expect(webPreview).toContain("<NativeHeaderTopInset");
    expect(webPreview).toContain('contentInsetAdjustmentBehavior={webViewInsetHandled ? "never" : "automatic"}');

    // Settings Memory + MemoryV2 + ScheduledTask pickers
    const settingsMemory = readSource("features/settings/SettingsMemoryRouteScreen.tsx");
    expect(settingsMemory).not.toMatch(/if \(!validateMemoryDestination\(params\)\)\s*return \(\s*<SettingsScreen[^>]*>\s*<Copy>/);
    expect(settingsMemory).not.toMatch(/if \(!readAllowed && !adminAllowed && !writeAllowed\)\s*return <Copy>/);
    expect(settingsMemory).toContain("topBanner={statusBanner}");
    expect(settingsMemory).toContain("<NativeHeaderTopInset enabled={Boolean(error)}");

    const memoryV2 = readSource("features/settings/MemoryV2Screen.tsx");
    expect(memoryV2.match(/\{topBanner\}/g)?.length).toBeGreaterThanOrEqual(3);

    const scheduledPickers = readSource("features/settings/ScheduledTaskPickerScreens.tsx");
    expect(scheduledPickers).toContain("<ScreenScrollView>");

    // Thread fallbacks & NewTask draft
    const threadFallback = readSource("features/threads/thread-route-fallback.tsx");
    expect(threadFallback).toContain("<NativeHeaderTopInset");

    const draftRoute = readSource("features/threads/NewTaskDraftRouteScreen.tsx");
    expect(draftRoute).toContain("<ScreenScrollView");
    expect(draftRoute).toContain("<NativeHeaderTopInset");
  });

  it("guards pre-iOS 26 overlap decoupling, first-frame fallbacks, global error boundary, and zero double-padding", () => {
    // Thread, GoatBot, and Home must NEVER gate top-inset clearance on Liquid Glass availability.
    const threadRoute = readSource("features/threads/ThreadRouteScreen.tsx");
    expect(threadRoute).toContain('usesAutomaticContentInsets={Platform.OS === "ios"}');
    expect(threadRoute).not.toContain("usesAutomaticContentInsets={usesNativeHeaderGlass}");

    const goatBot = readSource("features/goat-bot/GoatBotScreen.tsx");
    expect(goatBot).toContain('const topInset = Platform.OS === "ios" ? headerHeight : 0;');
    expect(goatBot).not.toContain("NATIVE_LIQUID_GLASS_SUPPORTED");
    expect(goatBot).toContain("session.historyEnvironmentId !== null");

    const homeScreen = readSource("features/home/HomeScreen.tsx");
    expect(homeScreen).not.toContain("NATIVE_LIQUID_GLASS_SUPPORTED");
    expect(homeScreen).toContain("useNativeHeaderHeightContext");
    expect(homeScreen).toContain("useNativeHeaderTopInsetConsumed");
    expect(homeScreen).toContain('Platform.OS === "ios" && !tabHeaderAbove && !topInsetConsumed');
    const workspaceRoot = readSource("features/workspace/WorkspaceRootScreen.tsx");
    expect(workspaceRoot).toContain("<NativeHeaderTopInsetConsumedContext value={sidebarPicker}>");
    const workspaceTabBody = readSource("features/workspace/WorkspaceTabBody.tsx");
    expect(workspaceTabBody).toContain('<TransitionRows insetTop={props.tab === "settings"} />');

    // Terminal (every return wrapped actively), Legal WebView, PullRequest fallbacks, pageScreen TransitionRows, RenderErrorBoundary
    const terminal = readSource("features/terminal/ThreadTerminalRouteScreen.tsx");
    expect(terminal.match(/<NativeHeaderTopInset(?![^>]*enabled=\{false\})/g)?.length).toBeGreaterThanOrEqual(5);
    expect(terminal).not.toContain("nativeColumnMetrics?.safeArea.top ?? 0");

    const legal = readSource("features/settings/components/SettingsLegalDocumentRouteScreen.tsx");
    expect(legal).toContain("<NativeHeaderTopInset");
    expect(legal).toContain('contentInsetAdjustmentBehavior="never"');

    const pullRequest = readSource("features/pull-requests/PullRequestRouteScreen.tsx");
    expect(pullRequest).toContain("<TransitionRows insetTop />");
    expect(pullRequest).toContain("const hasReadStatusBanner = Boolean(diffUnavailable || loadingDiff || result.error);");
    expect(pullRequest).toContain("const hasAnyTopBanner = hasTopBanner || hasReadStatusBanner;");
    expect(pullRequest).toContain("hasAnyTopBanner ? 0 : insets.top");
    expect(pullRequest.match(/enabled=\{!hasAnyTopBanner\}/g)?.length).toBe(2);

    // Connections & ConnectionsNew / Pair must keep automatic and never re-add manual headerHeight paddingTop.
    const connections = readSource("features/connection/ConnectionsRouteScreen.tsx");
    expect(connections).toContain('contentInsetAdjustmentBehavior="automatic"');
    const connectionsNew = readSource("features/connection/ConnectionsNewRouteScreen.tsx");
    expect(connectionsNew).toContain('contentInsetAdjustmentBehavior="automatic"');
    expect(connectionsNew).not.toContain("headerHeight + 8");
    expect(connectionsNew).toContain("paddingTop: 8,");

    // ThreadSettingsSheet internal modal screens & RenderErrorBoundary global fallback
    const threadSettingsSheet = readSource("features/threads/ThreadSettingsSheet.tsx");
    expect(threadSettingsSheet).toContain("ThreadSettingsPickerScreen");

    const deferred = readSource("deferred-route-screens.ts");
    expect(deferred).toContain("insetFallbackTop: true");

    const columnContent = readSource("native/NativeColumnContent.ios.tsx");
    expect(columnContent).toContain("<TransitionRows insetTop />");

    const errorBoundary = readSource("components/RenderErrorBoundary.tsx");
    expect(errorBoundary).toContain("<NativeHeaderTopInset");
    expect(errorBoundary).toContain('contentInsetAdjustmentBehavior="never"');
  });
});
