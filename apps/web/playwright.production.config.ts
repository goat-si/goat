import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";

// Build separately with `pnpm build:prototype` before running this config.
process.env.GOAT2_PRODUCTION_AUDIT = "1";
const port = Number(process.env.GOAT2_WEB_PORT ?? 5794);

export default defineConfig({
  testDir: "e2e",
  testMatch: "lazy-production-audit.spec.ts",
  outputDir: "e2e/.results/production-audit",
  timeout: 60_000,
  use: { baseURL: `http://localhost:${port}`, browserName: "chromium", viewport: { width: 1440, height: 900 }, actionTimeout: 5000 },
  webServer: { command: `vite preview --port ${port} --strictPort`, url: `http://localhost:${port}`, reuseExistingServer: false },
});
