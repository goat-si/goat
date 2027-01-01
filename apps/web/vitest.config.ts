import { playwright } from "@vitest/browser-playwright";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";
import { exfilTrapCommands } from "./src/test/exfilTrapCommands.ts";
import { stunListenerCommands } from "./src/test/stunListenerCommands.ts";
import { officePackAssetsPlugin, officePackEnginePlugin } from "./vite-plugin-office-packs.ts";
import { LIFTED_OPTIMIZE_DEPS, webAlias } from "./vite-resolve.ts";

// Vitest 5 applies process.env.VITEST_MAX_WORKERS after fileParallelism=false in resolveConfig(),
// clobbering serial perf suites on CI runners that set VITEST_MAX_WORKERS=6 globally.
if (process.argv.includes("--no-file-parallelism")) {
  delete process.env.VITEST_MAX_WORKERS;
}

const localChromium = process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
const playwrightProvider = playwright(
  localChromium ? { launchOptions: { executablePath: localChromium } } : {},
);

const COMPILED_UNIT_TESTS = [
  "src/i18n/openScreenLanguage.test.tsx",
  "src/agents/AgentsSurface.test.ts",
  "src/agents/useProviderUsage.test.tsx",
  "src/app/modeOverlays.test.tsx",
  "src/app/useBotPendingTimeline.test.tsx",
  "src/auth/AccountMeshJoinPanel.test.tsx",
  "src/auth/CloudAuthGate.readyDispatch.test.tsx",
  "src/fleet/AddMachineDialog.test.tsx",
  "src/hosted/hostedQrAuth.test.ts",
  "src/host/machineInterest.test.tsx",
  "src/lib/renderPhase.test.tsx",
  "src/lib/selectedSnapshot.test.tsx",
  "src/mux/MuxStage.test.tsx",
  "src/mux/SidebarTerminals.test.tsx",
  "src/onboarding/accountJoinDock.test.tsx",
  "src/onboarding/codeJoin.test.tsx",
  "src/providers/ModelChip.deferred.test.tsx",
  "src/providers/ModelChip.resets.test.tsx",
  "src/settings/ActiveWebSessionsCard.test.tsx",
  "src/settings/ComputerUseCursorSettingsCard.locale.test.tsx",
  "src/settings/StorageSettingsPage.test.tsx",
  "src/settings/pairPhoneInviteLink.test.tsx",
  "src/settings/pairPhoneOutcome.test.tsx",
  "src/threads/useSidebarCards.test.tsx",
  "src/threads/thread-mode/queuedEditController.test.tsx",
  "src/ui-state/shellPolish.test.tsx",
  "src/components/chat/__tests__/visualizeSecurity.test.ts",
  "src/assets/assetUrls.test.tsx",
  "src/assets/assetUrls.remint.test.tsx",
  "src/components/BranchToolbarBranchSelector.test.tsx",
  "src/components/chat/ComposerVoiceModels.test.tsx",
  "src/components/chat/ExpandedImageDialog.test.tsx",
  "src/components/chat/SecretRequestCard.test.tsx",
  "src/components/chat/detailsDocks.test.tsx",
  "src/components/chat/mcpCards.test.tsx",
  "src/components/sidebar/SidebarThreadUndoNotice.test.tsx",
  "src/changes/DiffPanelFallback.test.tsx",
  "src/changes/V1ChangesSurface.live.test.tsx",
  "src/changes/liveMidTurnDiff.test.tsx",
  "src/composer/V1ThreadComposer.test.tsx",
  "src/composer/ComposerPromptEditor.test.tsx",
  "src/composer/composerImeKeys.test.tsx",
  "src/composer/composerAutocompleteScale.test.ts",
  "src/composer/composerTriggers.test.ts",
  "src/composer/threadContextDrag.test.tsx",
  "src/details/ComputerUseAppsSection.replayRefresh.test.tsx",
  "src/components/BranchToolbarLanguage.test.tsx",
  "src/details/ComputerUseAppsSection.test.tsx",
  "src/details/V1ThreadDetailsPopover.controls.test.tsx",
  "src/device/DeviceSettingsScreen.test.tsx",
  "src/forge/V1ThreadPrChip.test.tsx",
  "src/forge/forgeUi.test.tsx",
  "src/generalSettings.test.tsx",
  "src/inbox/InboxScreen.test.tsx",
  "src/navigationBridge.test.tsx",
  "src/palette/branchDelete.test.tsx",
  "src/perf/idleWork.test.tsx",
  "src/preview-sessions/livePictureSource.test.tsx",
  "src/rightPanel/V1ThreadRightPanelPolish.test.tsx",
  "src/skillsMcpRemote.test.tsx",
  "src/skillsMcpSettings.test.tsx",
  "src/storageSettings.test.tsx",
  "src/timeline/timelineEmbeds.test.tsx",
  "src/timeline/turnDiffSummaries.test.tsx",
  "src/timeline/uxClosures.test.tsx",
  "src/updates/ProviderUpdatesAction.desktop.test.tsx",
  "src/usage/usage.test.tsx",
  "src/useComposerAttachmentUploads.transport.test.tsx",
  "src/worktree/SetupRefusalCard.test.tsx",
  "src/slot-features/bot-inspector/BotOverviewTasks.test.tsx",
  "src/state/queries.test.tsx",
];

export default defineConfig({
  assetsInclude: ["**/*.wasm"],
  plugins: [officePackEnginePlugin(), officePackAssetsPlugin({ hosted: false })],
  optimizeDeps: {
    rolldownOptions: { plugins: [officePackEnginePlugin()] },
    include: [
      ...LIFTED_OPTIMIZE_DEPS,
      "saxes",
      "@noble/ciphers/aes.js",
      "@noble/hashes/hmac.js",
      "@noble/hashes/legacy.js",
      "@noble/hashes/sha2.js",
      "@noble/hashes/utils.js",
      "@betteroffice/docx/editor",
      "@betteroffice/docx/layout",
      "@betteroffice/docx/layout/render",
      "@betteroffice/docx/yrs",
      "@betteroffice/fonts",
      "@betteroffice/fonts-cjk",
      "@betteroffice/pptx",
      "@betteroffice/xlsx",
      "@betteroffice/xlsx/headless",
      // Office slide text (src/office/slide-text.ts): found mid-run on a cold cache, it reloaded every open browser test.
      "effect/Function",
    ],
  },
  resolve: { alias: webAlias },
  test: {
    projects: [
      {
        extends: true,
        test: {
          name: "unit",
          include: ["src/**/*.test.{ts,tsx}"],
          exclude: ["src/**/*.browser.test.{ts,tsx}", "src/**/*.perf.test.ts"],
          environment: "node",
          // Lets TipTap's deferred editor destroy finish before a jsdom file's environment is torn down.
          setupFiles: ["./src/test/drainDeferredEditorDestroy.ts", "./src/test/preloadWebLocale.ts", "./src/test/registerWebCatalogGroups.ts", "./src/test/markdownHtmlParser.setup.ts"],
        },
      },
      {
        // The unit tests of components and hooks React Compiler compiles since the bailout cleanup, run again with the
        // compiler on as the app ships (devlog 2026-12-09-web-react-compiler-bailouts-batch2), so a compiled-only
        // behavior change fails here. Add a file when a function leaves scripts/react-compiler-bailouts.json.
        extends: true,
        plugins: [react({ compiler: true })],
        test: {
          name: "unit-compiled",
          include: COMPILED_UNIT_TESTS,
          environment: "node",
          setupFiles: ["./src/test/drainDeferredEditorDestroy.ts", "./src/test/preloadWebLocale.ts", "./src/test/registerWebCatalogGroups.ts", "./src/test/markdownHtmlParser.setup.ts"],
        },
      },
      {
        // Timing gates (P5-N notifications re-check, PRD perf.md #14): one file at a time, apart from the unit suite.
        extends: true,
        test: {
          name: "perf",
          include: ["src/**/*.perf.test.ts"],
          environment: "node",
          fileParallelism: false,
          setupFiles: ["./src/test/registerWebCatalogGroups.ts", "./src/test/markdownHtmlParser.setup.ts"],
          // The harness collects the setup's garbage (the store copies its card map per card frame) before each timed
          // step, so a collection owed by setup does not land inside the 16 ms budget.
          pool: "forks",
          execArgv: ["--expose-gc"],
        },
      },
      {
        extends: true,
        plugins: [
          react({ compiler: true }), // as the app ships (vite.config.ts)
          {
            // Vitest 5.1.2's vitest:browser:worker prepends globalThis.__vitest_browser_runner__
            // at the top of the worker entry, which runs AFTER hoisted static ESM imports.
            // Injecting a static first import ensures __vitest_browser_runner__ exists before any
            // imported worker dependency (e.g. @betteroffice/pptx) executes top-level code.
            name: "goat2:vitest-worker-runner-first",
            enforce: "pre",
            resolveId(id) {
              if (id === "\0goat2-vitest-worker-runner") return id;
            },
            load(id) {
              if (id === "\0goat2-vitest-worker-runner") {
                return "globalThis.__vitest_browser_runner__ ??= { wrapDynamicImport: (f, specifier) => f(specifier) };";
              }
            },
            transform(code, id) {
              if (/(?:\?|&)worker_file&type=module(?:&|$)/.test(id)) {
                return `import "\\0goat2-vitest-worker-runner";\n${code}`;
              }
            },
          },
        ],
        test: {
          name: "browser",
          include: ["src/**/*.browser.test.{ts,tsx}"],
          exclude: ["src/**/*.performance.browser.test.tsx"],
          // One localStorage per test file: parallel files otherwise share the origin's and rehydrate each other's state.
          setupFiles: ["./src/test/isolateBrowserStorage.ts", "./src/test/registerWebCatalogGroups.ts", "./src/test/markdownHtmlParser.setup.ts"],
          browser: {
            enabled: true,
            headless: true,
            provider: playwrightProvider,
            instances: [{ browser: "chromium" }],
            // The exfiltration proofs listen on loopback from Node (src/test/exfilTrapCommands.ts, stunListenerCommands.ts).
            commands: { ...exfilTrapCommands, ...stunListenerCommands },
          },
        },
      },
      {
        // Frame-rate and commit-time gates in Chromium, run on their own (`vitest run --project browser-perf`): beside
        // the browser project's parallel tabs the 100-row scroll fell to 51.8 fps against its 55 fps floor.
        extends: true,
        plugins: [react({ compiler: true })],
        test: {
          name: "browser-perf",
          include: ["src/**/*.performance.browser.test.tsx"],
          fileParallelism: false,
          setupFiles: ["./src/test/isolateBrowserStorage.ts", "./src/test/registerWebCatalogGroups.ts", "./src/test/markdownHtmlParser.setup.ts"],
          browser: { enabled: true, headless: true, provider: playwrightProvider, instances: [{ browser: "chromium" }] },
        },
      },
    ],
  },
});
