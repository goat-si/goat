import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";
const port = Number(process.env.GOAT2_WEB_PORT ?? 5738);
export default defineConfig({
  testDir: "e2e", testMatch: "compact-availability.real.spec.ts", workers: 1,
  outputDir: "e2e/.results-compact-real", timeout: 120_000,
  use: { baseURL: `http://127.0.0.1:${port}`, browserName: "chromium", actionTimeout: 10_000 },
  webServer: { command: `vite --host 127.0.0.1 --port ${port} --strictPort`, url: `http://127.0.0.1:${port}`, reuseExistingServer: false },
});
