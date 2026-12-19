import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";

// Entry headroom zero-flash check (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom): real Chromium against a
// production build, so the chunks the first frame leaves out load the way they do in the app. Build first:
//   pnpm --filter @goat2/web build:prototype && pnpm --filter @goat2/web exec playwright test -c playwright.entry-headroom.config.ts
process.env.GOAT2_ENTRY_HEADROOM_AUDIT = "1";
const port = Number(process.env.GOAT2_WEB_PORT ?? 5795);

export default defineConfig({
  testDir: "e2e",
  testMatch: "entry-headroom-zero-flash.spec.ts",
  outputDir: "e2e/.results/entry-headroom",
  timeout: 60_000,
  use: { baseURL: `http://localhost:${port}`, browserName: "chromium", viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1, actionTimeout: 5000, launchOptions: { executablePath: process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH } },
  webServer: { command: `vite preview --port ${port} --strictPort`, url: `http://localhost:${port}`, reuseExistingServer: false },
});
