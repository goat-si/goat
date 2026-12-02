import { defineConfig } from "@playwright/test";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const port = Number(process.env.GOAT2_ACC_WEB_PORT ?? 5811);
const dist = process.env.GOAT2_ACC_WEB_DIST ?? join(homedir(), ".cache/goat2/scratch/acc/web-dist");
const chromePath = "/usr/bin/google-chrome-stable";

export default defineConfig({
  testDir: "e2e/acc",
  testMatch: "*.spec.ts",
  outputDir: "e2e/acc/.results",
  workers: Number(process.env.GOAT2_ACC_WORKERS ?? 2),
  retries: 0,
  timeout: 180_000,
  expect: { timeout: 20_000 },
  reporter: [["list"], ["json", { outputFile: "e2e/acc/.results/report.json" }]],
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    deviceScaleFactor: 1,
    browserName: "chromium",
    viewport: { width: 1440, height: 900 },
    actionTimeout: 15_000,
    ...(existsSync(chromePath) ? { launchOptions: { executablePath: chromePath } } : {}),
  },
  webServer: {
    command: `vite preview --outDir ${dist} --host 127.0.0.1 --port ${port} --strictPort`,
    url: `http://127.0.0.1:${port}`,
    reuseExistingServer: true,
    timeout: 60_000,
  },
});
