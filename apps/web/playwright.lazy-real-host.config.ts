import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";
import { homedir } from "node:os";
import path from "node:path";

// Build with `pnpm --filter @goat2/web build` first. The coordinator starts the
// isolated host; this config serves the already-built dist with Vite preview.
process.env.GOAT2_LAZY_REAL_HOST_AUDIT = "1";
const port = Number(process.env.GOAT2_WEB_PORT ?? 5795);

export default defineConfig({
  testDir: "e2e",
  testMatch: "lazy-real-host-audit.spec.ts",
  outputDir: path.join(homedir(), ".cache/goat2/scratch/rb3/lazy-real-host/results"),
  timeout: 60_000,
  workers: 1,
  reporter: "list",
  use: { baseURL: `http://localhost:${port}`, browserName: "chromium", viewport: { width: 1440, height: 900 }, actionTimeout: 5000, trace: "off", screenshot: "off", video: "off" },
  webServer: { command: `vite preview --bypass-lock --port ${port} --strictPort`, url: `http://localhost:${port}`, reuseExistingServer: false },
});
