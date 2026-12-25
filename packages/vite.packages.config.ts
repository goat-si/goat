import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { resolve } from "node:path";

// v1 goat@916b5ccc1b2 vite.config.ts:235-240,328-370 (package test settings).
// The setup files below live in packages/shared, and pnpm can give shared a different vite-plus peer instance than
// the package under test (contracts and shared use one, pen-protocol has its own). A second
// instance has no running suite, so longTempDir.ts's afterAll threw "Vitest failed to find the current suite" and
// every file failed at setup. Setup files and tests must import the runner's own copy.
const runnerTestEntry = resolve(process.cwd(), "node_modules/vite-plus/dist/test/index.js");

export default {
  ...(existsSync(runnerTestEntry) ? { resolve: { alias: { "vite-plus/test": runnerTestEntry } } } : {}),
  test: {
    environment: "node",
    env: { VP_REMOTE_CACHE: "off", VP_REMOTE_CACHE_URL: "" },
    exclude: ["**/.repos/**", "**/.t3/**", "**/node_modules/**", "**/dist/**", "**/dist-electron/**", "**/.{idea,git,cache,output,temp}/**",
    ],
    hookTimeout: 60_000,
    testTimeout: 60_000,
    allowOnly: !process.env.CI,
    retry: 0,
    fakeTimers: { toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "setImmediate", "clearImmediate", "Date", "performance", "requestAnimationFrame", "cancelAnimationFrame", "requestIdleCallback", "cancelIdleCallback"] },
    setupFiles: ["longTempDir.ts", "providerEnv.ts", "gitEnv.setup.ts", "markdownHtmlParser.setup.ts"].map((file) => fileURLToPath(new URL(`./shared/src/testing/${file}`, import.meta.url))),
    globalSetup: [fileURLToPath(new URL("../scripts/lib/node-runtime.ts", import.meta.url)), fileURLToPath(new URL("./shared/src/testing/gitConfigGuard.ts", import.meta.url))],
  },
};
