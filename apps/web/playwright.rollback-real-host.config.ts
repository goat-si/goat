import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";

// Real-host proof for checkpoint rollback safety (rollback-real-host.real.spec.ts): build target/debug/goat2-host first.
// The spec starts its own isolated host and allows this dev server's origin.
process.env.GOAT2_WEB_PORT ??= "5741";
const port = Number(process.env.GOAT2_WEB_PORT);
export default defineConfig({
  testDir: "e2e",
  testMatch: "rollback-real-host.real.spec.ts",
  outputDir: "e2e/.results-rollback-real-host",
  workers: 1,
  timeout: 120_000,
  use: { baseURL: `http://localhost:${port}`, browserName: "chromium", actionTimeout: 10_000, launchOptions: { executablePath: process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH } },
  webServer: { command: `vite --port ${port} --strictPort`, url: `http://localhost:${port}`, reuseExistingServer: false },
});
