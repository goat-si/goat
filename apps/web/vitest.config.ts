import { playwright } from "@vitest/browser-playwright";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";
import { v1Aliases } from "./vite-plugin-v1.ts";

// Vitest 5 applies process.env.VITEST_MAX_WORKERS after fileParallelism=false in resolveConfig(),
// clobbering serial perf suites on CI runners that set VITEST_MAX_WORKERS=6 globally.
if (process.argv.includes("--no-file-parallelism")) {
  delete process.env.VITEST_MAX_WORKERS;
}

const ghostty = "src/v1/terminal/ghostty";
const localChromium = process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
const playwrightProvider = playwright(
  localChromium ? { launchOptions: { executablePath: localChromium } } : {},
);

const COMPILED_UNIT_TESTS = [
  "src/agents/AgentsSurface.test.ts",
  "src/agents/useProviderUsage.test.tsx",
  "src/app/modeOverlays.test.tsx",
  "src/host/machineInterest.test.tsx",
  "src/lib/renderPhase.test.tsx",
  "src/mux/MuxStage.test.tsx",
  "src/mux/SidebarTerminals.test.tsx",
  "src/providers/ModelChip.deferred.test.tsx",
  "src/providers/ModelChip.resets.test.tsx",
  "src/settings/StorageSettingsPage.test.tsx",
  "src/settings/pairPhoneOutcome.test.tsx",
  "src/threads/useSidebarCards.test.tsx",
  "src/ui-state/shellPolish.test.tsx",
  "src/v1/components/chat/__tests__/visualizeSecurity.test.ts",
  "src/v1/seam/assets/assetUrls.test.tsx",
  "src/v1/seam/assets/assetUrls.remint.test.tsx",
  "src/v1/seam/components/BranchToolbarBranchSelector.test.tsx",
  "src/v1/seam/components/chat/ComposerVoiceModels.test.tsx",
  "src/v1/seam/components/chat/ExpandedImageDialog.test.tsx",
  "src/v1/seam/components/chat/SecretRequestCard.test.tsx",
  "src/v1/seam/components/chat/detailsDocks.test.tsx",
  "src/v1/seam/components/chat/mcpCards.test.tsx",
  "src/v1/seam/components/sidebar/SidebarThreadUndoNotice.test.tsx",
  "src/v1/seam/goat2/changes/DiffPanelFallback.test.tsx",
  "src/v1/seam/goat2/changes/V1ChangesSurface.live.test.tsx",
  "src/v1/seam/goat2/changes/liveMidTurnDiff.test.tsx",
  "src/v1/seam/goat2/composer/V1ThreadComposer.test.tsx",
  "src/v1/seam/goat2/composer/composerTriggers.test.ts",
  "src/v1/seam/goat2/composer/threadContextDrag.test.tsx",
  "src/v1/seam/goat2/details/ComputerUseAppsSection.replayRefresh.test.tsx",
  "src/v1/seam/goat2/details/ComputerUseAppsSection.test.tsx",
  "src/v1/seam/goat2/details/V1ThreadDetailsPopover.controls.test.tsx",
  "src/v1/seam/goat2/device/DeviceSettingsScreen.test.tsx",
  "src/v1/seam/goat2/forge/V1ThreadPrChip.test.tsx",
  "src/v1/seam/goat2/forge/forgeUi.test.tsx",
  "src/v1/seam/goat2/generalSettings.test.tsx",
  "src/v1/seam/goat2/inbox/InboxScreen.test.tsx",
  "src/v1/seam/goat2/navigationBridge.test.tsx",
  "src/v1/seam/goat2/palette/branchDelete.test.tsx",
  "src/v1/seam/goat2/preview-sessions/livePictureSource.test.tsx",
  "src/v1/seam/goat2/rightPanel/V1ThreadRightPanelPolish.test.tsx",
  "src/v1/seam/goat2/skillsMcpRemote.test.tsx",
  "src/v1/seam/goat2/skillsMcpSettings.test.tsx",
  "src/v1/seam/goat2/storageSettings.test.tsx",
  "src/v1/seam/goat2/timeline/timelineEmbeds.test.tsx",
  "src/v1/seam/goat2/timeline/turnDiffSummaries.test.tsx",
  "src/v1/seam/goat2/timeline/uxClosures.test.tsx",
  "src/v1/seam/goat2/updates/ProviderUpdatesAction.desktop.test.tsx",
  "src/v1/seam/goat2/usage/usage.test.tsx",
  "src/v1/seam/goat2/useComposerAttachmentUploads.transport.test.tsx",
  "src/v1/seam/goat2/worktree/SetupRefusalCard.test.tsx",
  "src/v1/seam/state/queries.test.tsx",
];

export default defineConfig({
  plugins: [v1Aliases(fileURLToPath(new URL(".", import.meta.url)))],
  assetsInclude: ["**/*.wasm"],
  optimizeDeps: { include: ["@noble/hashes/legacy.js", "@noble/hashes/sha2.js", "@noble/hashes/utils.js"] },
  resolve: {
    alias: [
      { find: "vite-plus/test", replacement: "vitest" },
      // The v1 key and ABI tests reach these fixtures from the original repo root.
      {
        find: /^\.\.\/\.\.\/\.\.\/\.\.\/\.\.\/native\/libghostty-vt\//,
        replacement: fileURLToPath(new URL("./src/v1/native/libghostty-vt/", import.meta.url)),
      },
    ],
  },
  test: {
    projects: [
      {
        extends: true,
        test: {
          name: "unit",
          include: ["src/**/*.test.{ts,tsx}"],
          exclude: ["src/**/*.browser.test.{ts,tsx}", "src/**/*.perf.test.ts", "src/v1/{apps,hooks}/**"],
          environment: "node",
          // Lets TipTap's deferred editor destroy finish before a jsdom file's environment is torn down.
          setupFiles: ["./src/test/drainDeferredEditorDestroy.ts", "./src/test/preloadWebLocale.ts"],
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
          setupFiles: ["./src/test/drainDeferredEditorDestroy.ts", "./src/test/preloadWebLocale.ts"],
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
          // The harness collects the setup's garbage (the store copies its card map per card frame) before each timed
          // step, so a collection owed by setup does not land inside the 16 ms budget.
          pool: "forks",
          execArgv: ["--expose-gc"],
        },
      },
      {
        extends: true,
        plugins: [react({ compiler: true })], // as the app ships (vite.config.ts)
        test: {
          name: "browser",
          include: [`${ghostty}/*.browser.test.ts`, "src/v1/browser/*.browser.test.ts", "src/v1/seam/**/*.browser.test.tsx", "src/shell/*.browser.test.ts", "src/bot-home/*.browser.test.tsx", "src/providers/*.browser.test.tsx", "src/artifacts/*.browser.test.ts", "src/motion/*.browser.test.tsx"],
          exclude: ["src/**/*.performance.browser.test.tsx"],
          // One localStorage per test file: parallel files otherwise share the origin's and rehydrate each other's state.
          setupFiles: ["./src/test/isolateBrowserStorage.ts"],
          browser: { enabled: true, headless: true, provider: playwrightProvider, instances: [{ browser: "chromium" }] },
        },
      },
      {
        // Frame-rate and commit-time gates in Chromium, run on their own (`vitest run --project browser-perf`): beside
        // the browser project's parallel tabs the 100-row scroll fell to 51.8 fps against its 55 fps floor.
        extends: true,
        plugins: [react({ compiler: true })],
        test: {
          name: "browser-perf",
          include: ["src/v1/seam/**/*.performance.browser.test.tsx"],
          fileParallelism: false,
          setupFiles: ["./src/test/isolateBrowserStorage.ts"],
          browser: { enabled: true, headless: true, provider: playwrightProvider, instances: [{ browser: "chromium" }] },
        },
      },
    ],
  },
});
