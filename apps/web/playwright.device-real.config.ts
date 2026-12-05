import "./e2e/support/gitEnv.ts";
import { defineConfig } from "@playwright/test";

const port = Number(process.env.GOAT2_WEB_PORT ?? 5736);
export default defineConfig({
  testDir: "e2e",
  testMatch: /device-(panel|settings)\.real\.spec\.ts/,
  outputDir: "e2e/.results-device-panel",
  workers: 1,
  timeout: 240_000,
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    browserName: "chromium",
    viewport: { width: 1440, height: 900 },
    actionTimeout: 15_000,
  },
  webServer: {
    command: `vite --host 127.0.0.1 --port ${port} --strictPort`,
    url: `http://127.0.0.1:${port}`,
    reuseExistingServer: false,
  },
});
