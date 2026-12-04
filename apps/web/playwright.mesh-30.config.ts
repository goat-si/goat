import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";
import { homedir } from "node:os";
import { join } from "node:path";

// mesh-30 (PRD perf.md #14): run by scripts/mesh-30.sh only (lane D's fake 30-machine host). One test, one worker,
// its own port (GOAT2_WEB_PORT, default 5743) so it never meets the default suite's server. It measures the production
// build, as people run it (the dev server's development React is several times slower): built into lane scratch
// (MESH30_WEB_DIST), then served by vite preview. MESH30_DEV=1 serves the dev build instead, for readable profiles
// while tracing; never for a gate result.
const port = Number(process.env.GOAT2_WEB_PORT ?? 5743);
const dist = process.env.MESH30_WEB_DIST ?? join(homedir(), ".cache/goat2/scratch/goat2_ui/mesh30-dist");

export default defineConfig({
  testDir: "e2e",
  testMatch: /mesh-30\.spec\.ts$/,
  outputDir: "e2e/.results/mesh-30",
  timeout: 600_000,
  workers: 1,
  use: { baseURL: `http://localhost:${port}`, deviceScaleFactor: 1, browserName: "chromium", actionTimeout: 10_000 },
  webServer: {
    command: process.env.MESH30_DEV
      ? `vite --port ${port} --strictPort`
      : `vite build --outDir ${dist} --emptyOutDir && vite preview --outDir ${dist} --port ${port} --strictPort`,
    url: `http://localhost:${port}`,
    reuseExistingServer: false,
    timeout: 300_000,
  },
});
