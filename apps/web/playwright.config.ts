import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";

// Lanes share a machine (mac-studio runs several worktrees): each run starts its own dev server, so tests never hit
// another worktree's server on a reused port. GOAT2_WEB_PORT picks the port (default 5733); a busy port fails loudly.
const port = Number(process.env.GOAT2_WEB_PORT ?? 5733);
// GOAT2_E2E_BASE_URL (scripts/goat-browser-e2e.ts --base-url): run against a live isolated scratch host instead of a
// vite fake host, so no dev server starts.
const externalBaseUrl = process.env.GOAT2_E2E_BASE_URL || undefined;

export default defineConfig({
  testDir: "e2e",
  testIgnore: ["**/mesh-30.spec.ts", "**/many-threads.spec.ts", "**/fork-history.real.spec.ts", "**/startup-vcs-read.real.spec.ts", "**/concurrent-projects.real.spec.ts", "**/remote-worktree-base.real.spec.ts", "**/details-states.real.spec.ts", "**/restore-shelf.real.spec.ts", "**/preview-live-frames.real.spec.ts", "**/device-panel.real.spec.ts", "**/rollback-real-host.real.spec.ts"], // Dedicated configs own the real-host and large-workload proofs.
  outputDir: "e2e/.results",
  timeout: 60_000,
  use: { baseURL: externalBaseUrl ?? `http://localhost:${port}`, deviceScaleFactor: 1, browserName: "chromium", actionTimeout: 5000, launchOptions: { executablePath: process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH } },
  ...(externalBaseUrl ? {} : { webServer: { command: `vite --port ${port} --strictPort`, url: `http://localhost:${port}`, reuseExistingServer: false } }),
});
