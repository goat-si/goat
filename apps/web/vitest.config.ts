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
          include: [`${ghostty}/*.browser.test.ts`, "src/v1/browser/*.browser.test.ts", "src/v1/seam/**/*.browser.test.tsx", "src/shell/*.browser.test.ts", "src/bot-home/*.browser.test.tsx", "src/providers/*.browser.test.tsx", "src/artifacts/*.browser.test.ts"],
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
