import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";

// GOAT Apps on a real host (goat-apps*.real.spec.ts): build target/debug/goat2-host, goat2-acp-mcp-bridge, goat2-dev-pen-rust (-p goat2-pen-cli) and the web app first.
// Each test has a host of its own on an empty data folder. No retries, so that a flake is seen.
/** GOAT2_E2E_HOUR=1 (with -g) also runs what waits until the host ends a page's session, after an hour, and the desktop app. */
const hour = process.env.GOAT2_E2E_HOUR === "1";

export default defineConfig({
  testDir: "e2e",
  testMatch: "goat-apps*.real.spec.ts",
  outputDir: "e2e/.results/goat-apps-real",
  workers: 1,
  retries: 0,
  grepInvert: hour || process.env.GOAT2_E2E_DESKTOP ? undefined : /@hour|@desktop/,
  timeout: hour ? 80 * 60_000 : 180_000,
  expect: { timeout: 60_000, toPass: { timeout: 60_000 } },
  use: { browserName: "chromium", viewport: { width: 1440, height: 900 }, actionTimeout: 15_000, launchOptions: { executablePath: process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH } },
});
