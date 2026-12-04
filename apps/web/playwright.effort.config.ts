import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";
const port = 5749;
export default defineConfig({
  testDir: "e2e", testMatch: "composer-effort.spec.ts", timeout: 30000,
  use: { baseURL: `http://localhost:${port}`, browserName: "chromium", launchOptions: { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH } },
  webServer: { command: `vite --port ${port} --strictPort`, url: `http://localhost:${port}`, reuseExistingServer: false },
});
