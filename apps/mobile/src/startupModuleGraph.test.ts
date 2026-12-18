// @effect-diagnostics nodeBuiltinImport:off - walks real source files on disk.
// Guards app start: modules only a later route or feature needs must stay off the static import graph
// from index.ts and App.tsx. Imports count when they run while a module initializes; require() and
// import() inside functions (route loaders, locale catalogs, the shell parser) count as deferred.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

interface AstNode {
  readonly type: string;
  readonly [field: string]: unknown;
}
interface AstPath {
  readonly node: AstNode;
  readonly parentPath: AstPath | null;
}
interface WorkspacePackage {
  readonly name: string;
  readonly dir: string;
  readonly exports: unknown;
  readonly main: string | undefined;
}

const MOBILE_ROOT = NodePath.resolve(__dirname, "..");
const WORKSPACE_ROOT = NodePath.resolve(MOBILE_ROOT, "../..");
const IOS_EXTENSIONS = [
  ".ios.ts",
  ".ios.tsx",
  ".native.ts",
  ".native.tsx",
  ".ts",
  ".tsx",
  ".js",
  ".mjs",
  ".json",
];
const FUNCTIONS = new Set([
  "FunctionExpression",
  "ArrowFunctionExpression",
  "FunctionDeclaration",
  "ObjectMethod",
  "ClassMethod",
  "ClassPrivateMethod",
]);
const babel = NodeModule.createRequire(NodePath.join(MOBILE_ROOT, "package.json"))(
  "@babel/core",
) as {
  parseSync(code: string, options: Record<string, unknown>): AstNode | null;
  traverse(ast: AstNode, visitors: Record<string, (path: AstPath) => void>): void;
};
// Metro resolves these workspace files to mobile stand-ins (metro.config.js resolveRequest).
const REDIRECTS = new Map(
  Object.entries(
    NodeModule.createRequire(NodePath.join(MOBILE_ROOT, "package.json"))(
      "./startup-module-redirects.js",
    ) as Record<string, string>,
  ).map(([from, to]) => [NodePath.join(WORKSPACE_ROOT, from), NodePath.join(WORKSPACE_ROOT, to)]),
);

function workspacePackages(): ReadonlyArray<WorkspacePackage> {
  const out: Array<WorkspacePackage> = [];
  for (const group of ["apps", "apps/mobile/modules", "packages"]) {
    for (const entry of NodeFS.readdirSync(NodePath.join(WORKSPACE_ROOT, group), {
      withFileTypes: true,
    })) {
      const manifest = NodePath.join(WORKSPACE_ROOT, group, entry.name, "package.json");
      if (!entry.isDirectory() || !NodeFS.existsSync(manifest)) continue;
      const json = JSON.parse(NodeFS.readFileSync(manifest, "utf8")) as {
        name?: string;
        exports?: unknown;
        main?: string;
      };
      if (json.name)
        out.push({
          name: json.name,
          dir: NodePath.dirname(manifest),
          exports: json.exports,
          main: json.main,
        });
    }
  }
  return out.sort((a, b) => b.name.length - a.name.length);
}

function pickCondition(target: unknown): string | null {
  if (typeof target === "string") return target;
  if (target === null || typeof target !== "object") return null;
  for (const condition of ["react-native", "import", "default", "require", "types"]) {
    const picked = pickCondition((target as Record<string, unknown>)[condition]);
    if (picked !== null) return picked;
  }
  return null;
}

function resolveExport(pkg: WorkspacePackage, subpath: string): string | null {
  if (pkg.exports === undefined) return subpath === "." ? (pkg.main ?? "./index") : subpath;
  if (typeof pkg.exports === "string") return subpath === "." ? pkg.exports : null;
  const exportsMap = pkg.exports as Record<string, unknown>;
  if (!Object.keys(exportsMap).some((key) => key.startsWith(".")))
    return subpath === "." ? pickCondition(exportsMap) : null;
  if (subpath in exportsMap) return pickCondition(exportsMap[subpath]);
  for (const [key, value] of Object.entries(exportsMap)) {
    const [prefix = "", suffix = ""] = key.split("*");
    if (key.includes("*") && subpath.startsWith(prefix) && subpath.endsWith(suffix)) {
      return (
        pickCondition(value)?.replace(
          "*",
          subpath.slice(prefix.length, subpath.length - suffix.length),
        ) ?? null
      );
    }
  }
  return null;
}

function resolveFile(base: string, platform: "ios" | "android"): string | null {
  const candidates = [base, base.replace(/\.[cm]?js$/, ".ts"), base.replace(/\.[cm]?js$/, ".tsx")];
  for (const extension of (platform === "ios" ? IOS_EXTENSIONS : IOS_EXTENSIONS.map((ext) => ext.replace(".ios.", ".android."))))
    candidates.push(base + extension, NodePath.join(base, "index" + extension));
  return (
    candidates.find((candidate) =>
      NodeFS.statSync(candidate, { throwIfNoEntry: false })?.isFile(),
    ) ?? null
  );
}

function runsAtInit(path: AstPath): boolean {
  for (let current = path.parentPath; current !== null; current = current.parentPath) {
    if (!FUNCTIONS.has(current.node.type)) continue;
    const parent = current.parentPath?.node;
    if (parent?.type !== "CallExpression" || parent.callee !== current.node) return false;
  }
  return true;
}

/**
 * Specifiers a module loads while it initializes; with `deferred`, also every import() and require() inside a function
 * (everything the module can ever load).
 */
function startupSpecifiers(file: string, deferred = false): ReadonlyArray<string> {
  const ast = babel.parseSync(NodeFS.readFileSync(file, "utf8"), {
    babelrc: false,
    configFile: false,
    filename: file,
    sourceType: "module",
    parserOpts: {
      plugins: [
        /\.[cm]?tsx?$/.test(file) ? "typescript" : "flow",
        ...(/\.[cm]?ts$/.test(file) ? [] : ["jsx"]),
      ],
    },
  });
  if (ast === null) throw new Error("could not parse " + file);
  const out: Array<string> = [];
  const source = (node: AstNode) => {
    const value = node.source as AstNode | null | undefined;
    if (value?.type === "StringLiteral") out.push(String(value.value));
  };
  const typeOnly = (node: AstNode, kind: string) => {
    const specifiers = (node.specifiers ?? []) as ReadonlyArray<AstNode>;
    return (
      node[kind] === "type" ||
      (specifiers.length > 0 && specifiers.every((specifier) => specifier[kind] === "type"))
    );
  };
  babel.traverse(ast, {
    ImportDeclaration: (path) =>
      typeOnly(path.node, "importKind") ? undefined : source(path.node),
    ExportNamedDeclaration: (path) =>
      typeOnly(path.node, "exportKind") ? undefined : source(path.node),
    ExportAllDeclaration: (path) =>
      path.node.exportKind === "type" ? undefined : source(path.node),
    CallExpression(path) {
      const callee = path.node.callee as AstNode;
      const [first] = path.node.arguments as ReadonlyArray<AstNode>;
      if (first?.type !== "StringLiteral") return;
      if (deferred && callee.type === "Import") {
        out.push(String(first.value));
        return;
      }
      if (
        callee.type === "Identifier" &&
        callee.name === "require" &&
        (deferred || runsAtInit(path))
      ) {
        out.push(String(first.value));
      }
    },
    ImportExpression(path) {
      const source = path.node.source as AstNode;
      if (deferred && source.type === "StringLiteral") out.push(String(source.value));
    },
  });
  return out;
}

/** npm package name of a bare specifier ("@scope/name/sub" -> "@scope/name"). */
function packageName(specifier: string): string {
  const parts = specifier.split("/");
  return specifier.startsWith("@") ? parts.slice(0, 2).join("/") : (parts[0] ?? specifier);
}

/**
 * Workspace files (apps and packages) reached from the entries, plus the npm packages those files
 * import while they initialize; node_modules itself is not walked.
 */
function startupGraph(entries: ReadonlyArray<string>, platform: "ios" | "android" = "ios", deferred = false): {
  readonly files: ReadonlySet<string>;
  readonly packages: ReadonlySet<string>;
  /** The import chain from an entry to a reached file or package, for failure messages. */
  readonly chain: (fileOrPackage: string) => string;
  /** Every reached file that imports the file or package while it initializes. */
  readonly importersOf: (fileOrPackage: string) => ReadonlyArray<string>;
} {
  const packages = workspacePackages();
  const seen = new Set<string>();
  const importer = new Map<string, string>();
  const importers = new Map<string, Set<string>>();
  const addImporter = (target: string, file: string) => {
    const known = importers.get(target) ?? new Set<string>();
    known.add(file);
    importers.set(target, known);
  };
  const external = new Map<string, string>();
  const queue = entries.map((entry) => NodePath.join(WORKSPACE_ROOT, entry));
  for (let file = queue.pop(); file !== undefined; file = queue.pop()) {
    if (seen.has(file)) continue;
    seen.add(file);
    if (!/\.[cm]?[jt]sx?$/.test(file) || file.endsWith(".d.ts")) continue;
    for (const specifier of startupSpecifiers(file, deferred)) {
      let target: string | null = null;
      if (specifier.startsWith("."))
        target = resolveFile(NodePath.resolve(NodePath.dirname(file), specifier), platform);
      else {
        const pkg = packages.find(
          (candidate) => specifier === candidate.name || specifier.startsWith(candidate.name + "/"),
        );
        const exported =
          pkg &&
          resolveExport(
            pkg,
            specifier === pkg.name ? "." : "./" + specifier.slice(pkg.name.length + 1),
          );
        if (pkg && exported) target = resolveFile(NodePath.resolve(pkg.dir, exported), platform);
        if (pkg === undefined) addImporter(packageName(specifier), file);
        if (pkg === undefined && !external.has(packageName(specifier)))
          external.set(packageName(specifier), file);
      }
      if (target === null) continue;
      const redirect = REDIRECTS.get(target);
      const next = redirect !== undefined && redirect !== file ? redirect : target;
      addImporter(next, file);
      if (!seen.has(next) && !importer.has(next)) importer.set(next, file);
      queue.push(next);
    }
  }
  const relative = (file: string) => NodePath.relative(WORKSPACE_ROOT, file);
  const chain = (fileOrPackage: string) => {
    const steps = external.has(fileOrPackage) ? [fileOrPackage] : [];
    for (
      let file: string | undefined =
        external.get(fileOrPackage) ?? NodePath.join(WORKSPACE_ROOT, fileOrPackage);
      file !== undefined;
      file = importer.get(file)
    )
      steps.unshift(relative(file));
    return steps.join(" -> ");
  };
  return {
    files: new Set([...seen].map(relative)),
    packages: new Set(external.keys()),
    chain,
    importersOf: (fileOrPackage) =>
      [
        ...(importers.get(fileOrPackage) ??
          importers.get(NodePath.join(WORKSPACE_ROOT, fileOrPackage)) ??
          []),
      ]
        .map(relative)
        .sort(),
  };
}

const DEFERRED_FROM_STARTUP = [
  // Route screens: Stack.tsx and goat-settings-screens.ts load them through deferredScreen.
  "apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx",
  "apps/mobile/src/features/settings/MemoryV2Screen.tsx",
  "apps/mobile/src/features/diagnostics/SettingsDiagnosticsRouteScreen.tsx",
  "apps/mobile/src/features/pull-requests/PullRequestRouteScreen.tsx",
  "apps/mobile/src/features/terminal/ThreadTerminalRouteScreen.tsx",
  // Conversation routes run at idle after the workspace list mounts (useSelectWorkspaceDetail).
  "apps/mobile/src/features/threads/ThreadRouteScreen.tsx",
  "apps/mobile/src/features/goat-bot/GoatBotRouteScreen.tsx",
  "apps/mobile/src/features/files/ZipArchiveView.tsx",
  "apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx",
  "apps/mobile/src/features/devices/DevicePreviewRouteScreen.tsx",
  "apps/mobile/src/features/development/ComponentCatalogScreen.tsx",
  // The shell parser behind embedded-script highlighting loads with the first shell highlight.
  "packages/client-runtime/src/work-log/embeddedScripts.ts",
  // remark-math (and KaTeX behind it) loads with the first text that can hold math; Metro hands
  // composer tokens the stand-in from startup-module-redirects.js.
  "packages/shared/src/markdownMath.ts",
  // Thread-link scanning parses only text where code could hide a link; Metro hands threadLinks.ts
  // the stand-in from startup-module-redirects.js, so remark-gfm loads with the first such parse.
  "packages/shared/src/threadLinkMarkdownParser.ts",
  // Only the active locale's catalog is decoded.
  ...["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"].map(
    (locale) => "apps/mobile/src/i18n/translations/" + locale + ".json",
  ),
];

// Modules App.tsx and Stack.tsx used to reach through one small named import: a prune helper, two
// header buttons, a context provider re-export, the usage widget and the arrangement sheet.
const FRAME_ZERO_LEAKS = [
  "apps/mobile/src/features/threads/NewTaskDraftRouteScreen.tsx",
  "apps/mobile/src/features/settings/components/SettingsLegalDocumentRouteScreen.tsx",
  "apps/mobile/src/features/threads/ThreadSettingsSheet.tsx",
  "apps/mobile/src/features/threads/ThreadSettingsCatalog.tsx",
  "apps/mobile/src/widgets/SubscriptionUsageCoordinator.tsx",
  "apps/mobile/src/features/threads/ThreadArrangementSheet.tsx",
];

// Root subsystems App.tsx mounts on every launch whose heavy halves load on first use: the command
// palette (opened by a shortcut), the copy feedback toast, voice recording and its edge pill, share
// ingestion and the background memory restore.
const ROOT_SUBSYSTEM_LEAKS = [
  "apps/mobile/src/features/keyboard/CommandPalette.tsx",
  "apps/mobile/src/features/threads/GitActionProgressOverlay.tsx",
  "apps/mobile/src/features/voice-input/voiceInputSession.ts",
  "apps/mobile/src/features/voice-input/LiveOrb.tsx",
  "apps/mobile/src/features/voice-input/LiveRtcMedia.tsx",
  "apps/mobile/src/features/voice-input/liveConversation.ts",
  "apps/mobile/src/features/voice-input/liveSpeech.ts",
  "apps/mobile/src/features/voice-input/liveReply.ts",
  "apps/mobile/src/features/voice-input/ComposerDictationControl.tsx",
  "apps/mobile/src/features/sharing/incoming-share-inbox.ts",
  "apps/mobile/src/features/settings/Goat2Memory.ts",
];
const ROOT_SUBSYSTEM_PACKAGES = ["expo-keep-awake", "expo-sharing"];
// Native modules that load on first use through src/native/lazyNativeModules.ts (expo-sharing is listed above).
const LAZY_NATIVE_PACKAGES = [
  "expo-document-picker",
  "expo-image-manipulator",
  "expo-image-picker",
  "expo-sqlite",
  "expo-web-browser",
];
const LAZY_NATIVE_FILES = [
  // Only sideload builds need the card, and the launch check loads the updater after mount.
  "apps/mobile/src/features/updates/AndroidApkUpdateCard.tsx",
  "apps/mobile/src/features/updates/androidApkUpdater.ts",
  "apps/mobile/src/features/updates/androidUpdaterNative.ts",
  "apps/mobile/src/features/updates/androidReleaseChecker.ts",
];
const SHARED_STARTUP_IMPORTERS: ReadonlyArray<readonly [string, ReadonlyArray<string>]> = [
  [
    "apps/mobile/src/features/fleet/FleetSwitcherSheet.tsx",
    ["apps/mobile/src/features/home/ThreadListFilters.tsx"],
  ],
];

const DEFERRED_WORKSPACE_AND_NAV_FILES = [
  "apps/mobile/src/features/agent-awareness/remoteRegistration.ts",
  "apps/mobile/src/features/agent-awareness/penLiveActivityBridge.ts",
  "apps/mobile/src/features/watch/watchCompanionBridge.ts",
  "apps/mobile/src/features/home/HomeRouteScreen.tsx",
  "apps/mobile/src/features/workspace/BotsTabNewBotSheet.tsx",
  // Non-initial workspace tabs, conditional chrome, and modals stay off synchronous app start.
  "apps/mobile/src/features/workspace/InboxTabScreen.tsx",
  "apps/mobile/src/features/workspace/LibraryTabScreen.tsx",
  "apps/mobile/src/features/settings/SettingsRouteScreen.tsx",
  "apps/mobile/src/features/workspace/ThreadsTabDemoView.tsx",
  // Post-paint root coordinators and showcase/legal helpers stay off synchronous app start.
  "apps/mobile/src/features/showcase/ShowcaseCaptureCoordinator.tsx",
  "apps/mobile/src/features/settings/components/SettingsLegalDocumentHeaderButtons.tsx",
  "apps/mobile/src/features/agent-awareness/notificationNavigation.ts",
  "apps/mobile/src/features/shortcuts/useAppShortcuts.ts",
  "apps/mobile/src/features/notes/notes-state.ts",
  "apps/mobile/src/features/goat-bot/MobileGoatBotHomeWorker.tsx",
  "apps/mobile/src/features/artifacts/ArtifactNotice.tsx",
  "apps/mobile/src/state/threadOutboxDelivery.ts",
  "apps/mobile/src/state/composer-attachment-uploads.ts",
  "apps/mobile/src/state/composerCameraRecovery.ts",
  "apps/mobile/src/features/threads/new-task-branch-checkout-store.ts",
  "apps/mobile/src/features/settings/scheduled-task-editor-state.ts",
  "apps/mobile/src/features/connection/permissionUpdateNotice.ts",
  "apps/mobile/src/features/threads/ThreadArrangementHost.tsx",
  "apps/mobile/src/native/ProjectChipIconImages.tsx",
  "apps/mobile/src/features/voice-input/voiceGrant.ts",
  "apps/mobile/src/features/voice-input/voiceEnvironment.ts",
  "apps/mobile/src/features/voice-input/VoiceAvailabilityObserver.tsx",
  "apps/mobile/src/lib/highlights.ts",
];
const DEFERRED_IOS_ONLY_WORKSPACE_FILES = [
  "apps/mobile/src/features/threads/ThreadNavigationSidebar.tsx",
  "apps/mobile/src/features/goat-bot/MobileBotRosterPanel.tsx",
  "apps/mobile/src/features/threads/CustomSnoozeSheet.ios.tsx",
  "apps/mobile/src/lib/composerImages.ts",
  "apps/mobile/src/features/workspace/WorkspaceSidebarTabs.ios.tsx",
  "apps/mobile/src/features/settings/SettingsMemoryEntryPoints.tsx",
  "apps/mobile/src/native/voiceTranscription.ios.ts",
];
const DEFERRED_ANDROID_ONLY_WORKSPACE_FILES = [
  "apps/mobile/src/features/workspace/BotsTabScreen.tsx",
  "apps/mobile/src/native/voiceTranscription.ts",
];
const DEFERRED_STARTUP_PACKAGES = [
  "expo-audio",
  "expo-notifications",
  "expo-widgets",
  "expo-quick-actions",
  // GFM (mdast-util-to-markdown and the micromark GFM extensions, about 100 modules) loads with the
  // first Markdown parse that needs it; app start reached it only through threadLinks.ts.
  "remark-gfm",
];
const DEFERRED_IOS_STARTUP_PACKAGES = [
  ...DEFERRED_STARTUP_PACKAGES,
  "@expo/ui",
  "@legendapp/list",
  "@react-native-ai/apple",
  "@react-native-menu/menu",
  "expo-video",
  "react-native-enriched-markdown",
  "@pierre/diffs",
  "micromark-util-decode-string",
  "remark-math",
];

describe("mobile startup module graph", { timeout: 120_000 }, () => {
  const { files, packages, chain, importersOf } = startupGraph([
    "apps/mobile/index.ts",
    "apps/mobile/src/App.tsx",
  ]);

  it("walks the real app start (so the guard below cannot pass on an empty graph)", () => {
    for (const reached of [
      "apps/mobile/src/Stack.tsx",
      "apps/mobile/src/deferred-route-screens.ts",
      "apps/mobile/src/deferred-startup-coordinators.tsx",
      "apps/mobile/src/features/workspace/WorkspaceRootScreen.tsx",
      "apps/mobile/src/features/layout/AdaptiveWorkspaceLayout.tsx",
      "apps/mobile/src/features/workspace/WorkspaceMuseDock.tsx",
      "apps/mobile/src/i18n/I18nProvider.tsx",
      "packages/shared/src/composerInlineTokens.ts",
      "apps/mobile/src/lib/markdownMathDeferred.ts",
    ]) {
      expect(files.has(reached), reached).toBe(true);
    }
    expect(files.size).toBeGreaterThan(1000);
    expect(packages.has("react-native"), "react-native").toBe(true);
  });

  it("keeps later routes, catalogs and parsers out of app start", () => {
    expect(DEFERRED_FROM_STARTUP.filter((file) => files.has(file))).toEqual([]);
  });

  it.each(FRAME_ZERO_LEAKS)("keeps %s out of app start", (file) => {
    expect(files.has(file), chain(file)).toBe(false);
  });

  it.each(ROOT_SUBSYSTEM_LEAKS)("keeps root subsystem module %s out of app start", (file) => {
    expect(files.has(file), chain(file)).toBe(false);
  });

  it.each(ROOT_SUBSYSTEM_PACKAGES)("keeps %s out of app start", (name) => {
    expect(packages.has(name), chain(name)).toBe(false);
  });

  it.each(LAZY_NATIVE_PACKAGES)("loads native package %s on first use, not at app start", (name) => {
    expect(packages.has(name), chain(name)).toBe(false);
  });

  it.each(LAZY_NATIVE_FILES)("loads %s on first use, not at app start", (file) => {
    expect(files.has(file), chain(file)).toBe(false);
  });

  it.each(SHARED_STARTUP_IMPORTERS)(
    "loads %s at app start only through its known importers",
    (target, known) => {
      expect(importersOf(target).filter((file) => !known.includes(file))).toEqual([]);
    },
  );

  it.each([...DEFERRED_WORKSPACE_AND_NAV_FILES, ...DEFERRED_IOS_ONLY_WORKSPACE_FILES])(
    "keeps deferred workspace/nav module %s out of iOS app start",
    (file) => {
      expect(files.has(file), chain(file)).toBe(false);
    },
  );

  it.each(DEFERRED_IOS_STARTUP_PACKAGES)(
    "keeps heavy package %s out of iOS app start",
    (name) => {
      expect(packages.has(name), chain(name)).toBe(false);
    },
  );

  it("keeps react-native-webview out of app start", () => {
    // Sees workspace files that import the package directly (iOS resolution); node_modules is not
    // walked. scripts/measure-startup-modules.mts on a real export covers third-party paths too.
    expect(packages.has("react-native-webview"), chain("react-native-webview")).toBe(false);
  });

  it("finds a deferred module once something imports it statically", () => {
    expect(startupSpecifiers(NodePath.join(MOBILE_ROOT, "src/lib/highlights.ts"))).not.toContain(
      "@goat2/client-runtime/work-log/embedded-scripts",
    );
    expect(startupSpecifiers(NodePath.join(MOBILE_ROOT, "src/Stack.tsx"))).toContain(
      "./deferred-route-screens",
    );
  });
});

describe("Android startup module graph", { timeout: 120_000 }, () => {
  const graph = startupGraph(["apps/mobile/index.ts", "apps/mobile/src/App.tsx"], "android");

  it("defers workspace extra tabs and the terminal sheet", () => {
    expect(graph.files.has("apps/mobile/src/features/workspace/WorkspaceRootScreen.android.tsx")).toBe(true);
    for (const file of ["apps/mobile/src/features/workspace/WorkspaceExtraTab.tsx", "apps/mobile/src/features/terminal/NewTerminalSheet.tsx"]) {
      expect(graph.files.has(file), graph.chain(file)).toBe(false);
    }
  });

  // expo-video starts on iOS through the inline players; on Android only video thumbnails load it, on first use.
  it.each([...LAZY_NATIVE_PACKAGES, "expo-sharing", "expo-video"])("loads native package %s on first use, not at app start", (name) => {
    expect(graph.packages.has(name), graph.chain(name)).toBe(false);
  });

  it.each(LAZY_NATIVE_FILES)("loads %s on first use, not at app start", (file) => {
    expect(graph.files.has(file), graph.chain(file)).toBe(false);
  });

  it.each([...DEFERRED_WORKSPACE_AND_NAV_FILES, ...DEFERRED_ANDROID_ONLY_WORKSPACE_FILES])(
    "keeps deferred workspace/nav module %s out of Android app start",
    (file) => {
      expect(graph.files.has(file), graph.chain(file)).toBe(false);
    },
  );

  it.each(DEFERRED_STARTUP_PACKAGES)(
    "keeps heavy package %s out of Android app start",
    (name) => {
      expect(graph.packages.has(name), graph.chain(name)).toBe(false);
    },
  );
});

// Mobile Pen L3-A: Pen runs on Rust (GoatPenRs) only. Nothing the app can load, now or later, reaches the Go-linked
// package or its native module. L3-B deleted the package (pen-go-free.test.ts keeps it deleted); this walk still catches
// a module that brings either back.
const GO_PEN_PACKAGE = "@goat/mobile-pen-native";
const GO_PEN_PACKAGE_DIR = "apps/mobile/modules/goat-pen/";
const GO_PEN_NATIVE_LOOKUP = /require(?:Optional)?NativeModule\s*(?:<[^>]*>)?\s*\(\s*["'`]GoatPen["'`]/;
// The sleep ingress and the offline outbox facade have no app caller yet (devlogs 2026-12-18-mobile-pen-l2c-wire.md and
// -l2d-wire.md): they are walked as entries of their own, so wiring them later cannot bring Go in either.
const UNWIRED_PEN_FACADES = ["apps/mobile/src/connection/penSleepIngress.ts", "apps/mobile/src/state/penOfflineOutbox.ts"];
const PEN_RUNTIME_SURFACES = [
  "apps/mobile/src/connection/penSocket.ts",
  "apps/mobile/src/connection/penTransportSwitch.ts",
  "apps/mobile/src/connection/penPairingServices.ts",
  "apps/mobile/src/connection/penHttpTunnel.ts",
  "apps/mobile/src/connection/penShell.ts",
  "apps/mobile/src/connection/platform.ts",
  "apps/mobile/src/lib/penServicesSwitch.ts",
];

describe.each(["ios", "android"] as const)("%s production module graph without Go Pen", { timeout: 120_000 }, (platform) => {
  const app = startupGraph(["apps/mobile/index.ts", "apps/mobile/src/App.tsx"], platform, true);
  const graph = startupGraph(["apps/mobile/index.ts", "apps/mobile/src/App.tsx", ...UNWIRED_PEN_FACADES], platform, true);

  it("walks deferred imports too, so the check below cannot pass on the startup graph alone", () => {
    const session = NodePath.join(MOBILE_ROOT, "src/features/cloud/mobileCloudSession.ts");
    expect(startupSpecifiers(session)).not.toContain("../../connection/penHttpTunnel");
    expect(startupSpecifiers(session, true)).toContain("../../connection/penHttpTunnel");
    expect(app.files.size).toBeGreaterThan(1000);
  });

  it.each(PEN_RUNTIME_SURFACES)("reaches the Pen runtime surface %s from app start", (file) => {
    expect(app.files.has(file), file).toBe(true);
  });

  it("never reaches the Go-linked package", () => {
    const reached = [...graph.files].filter((file) => file.startsWith(GO_PEN_PACKAGE_DIR));
    expect(reached.map((file) => graph.chain(file))).toEqual([]);
    expect(graph.packages.has(GO_PEN_PACKAGE)).toBe(false);
  });

  it("never looks up the Go GoatPen native module", () => {
    const lookups = [...graph.files].filter(
      (file) =>
        /\.[cm]?[jt]sx?$/.test(file) &&
        GO_PEN_NATIVE_LOOKUP.test(NodeFS.readFileSync(NodePath.join(WORKSPACE_ROOT, file), "utf8")),
    );
    expect(lookups.map((file) => graph.chain(file))).toEqual([]);
    // The pattern matches the deleted Go module's own lookup and not GoatPenRs.
    expect(GO_PEN_NATIVE_LOOKUP.test('requireNativeModule<GoatPenNativeModule>("GoatPen")')).toBe(true);
    expect(GO_PEN_NATIVE_LOOKUP.test('requireOptionalNativeModule("GoatPenRs")')).toBe(false);
  });
});
