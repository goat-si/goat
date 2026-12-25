import { defineConfig } from "@playwright/test";
import { homedir } from "node:os";
import path from "node:path";

import { requireTestBrowserOnStartupDisk } from "./src/test/testBrowserDisk.ts";

requireTestBrowserOnStartupDisk();
const port = Number(process.env.GOAT2_WEB_PORT ?? 5786);
export default defineConfig({
  testDir: "e2e", testMatch: "provider-skills.real.spec.ts", workers: 1, retries: 0,
  outputDir: path.join(homedir(), ".cache/goat2/scratch/pc-provider-e2e-results"),
  timeout: 120_000,
  use: { baseURL: `http://localhost:${port}`, browserName: "chromium", actionTimeout: 10_000, trace: "off", screenshot: "off", video: "off" },
  webServer: { command: `vite --port ${port} --strictPort`, url: `http://localhost:${port}`, reuseExistingServer: false },
});
