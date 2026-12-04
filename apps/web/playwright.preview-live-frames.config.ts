import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";

const port = Number(process.env.GOAT2_WEB_PORT ?? 5738);
export default defineConfig({
  testDir: "e2e",
  testMatch: "preview-live-frames.real.spec.ts",
  outputDir: "e2e/.results-preview-live-frames",
  workers: 1,
  timeout: 120_000,
  use: { baseURL: `http://127.0.0.1:${port}`, browserName: "chromium", actionTimeout: 10_000 },
  webServer: {
    command: `vite --host 127.0.0.1 --port ${port} --strictPort`,
    url: `http://127.0.0.1:${port}`,
    reuseExistingServer: false,
  },
});
