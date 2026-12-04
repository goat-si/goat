import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";
const port = Number(process.env.GOAT2_WEB_PORT ?? 5746);
export default defineConfig({
  testDir: "e2e", testMatch: "concurrent-projects.real.spec.ts", outputDir: "e2e/.results/concurrent-projects",
  workers: 1, timeout: 120_000,
  use: { baseURL: `http://127.0.0.1:${port}`, browserName: "chromium", actionTimeout: 10_000, reducedMotion: "reduce", viewport: { width: 1440, height: 1000 } },
  webServer: { cwd: process.cwd(), command: `vite --port ${port} --strictPort`, url: `http://127.0.0.1:${port}`, reuseExistingServer: false },
});
