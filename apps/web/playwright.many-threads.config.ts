import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";
import { homedir } from "node:os";
import { join } from "node:path";

const dist = join(homedir(), ".cache/goat2/scratch/p5u2/s25/dist");
// S25 sidebar measurement (lane P5-U2): a production build served by vite preview; the default config ignores the spec.
// Run: pnpm exec playwright test -c playwright.many-threads.config.ts (writes ~/.cache/goat2/scratch/p5u2/s25/metrics.json).
export default defineConfig({
  testDir: "e2e", testMatch: "many-threads.spec.ts", timeout: 180_000,
  use: { baseURL: "http://localhost:5793", browserName: "chromium", actionTimeout: 5000 },
  webServer: { command: `node scripts/vite-prototype.mjs build --outDir ${dist} --emptyOutDir && vite preview --outDir ${dist} --port 5793 --strictPort`, url: "http://localhost:5793", reuseExistingServer: false, timeout: 300_000 },
});
