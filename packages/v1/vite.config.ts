import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { basename, resolve } from "node:path";

// v1 goat@916b5ccc1b2 vite.config.ts:235-240,328-370 (package test settings).
const packageName = basename(process.cwd());
// The setup files below live in packages/v1/shared, and pnpm can give shared a different vite-plus peer instance than
// the package under test (shared's has jsdom@31, contracts' adds @vitest/ui; pen-protocol has its own). A second
// instance has no running suite, so longTempDir.ts's afterAll threw "Vitest failed to find the current suite" and
// every file failed at setup. Setup files and tests must import the runner's own copy.
const runnerTestEntry = resolve(process.cwd(), "node_modules/vite-plus/dist/test/index.js");

export default {
  ...(existsSync(runnerTestEntry) ? { resolve: { alias: { "vite-plus/test": runnerTestEntry } } } : {}),
  test: {
    environment: "node",
    env: { VP_REMOTE_CACHE: "off", VP_REMOTE_CACHE_URL: "" },
    exclude: ["**/.repos/**", "**/.t3/**", "**/node_modules/**", "**/dist/**", "**/dist-electron/**", "**/.{idea,git,cache,output,temp}/**",
      ...(packageName === "provider-opencode" ? [
        // v1 apps/server/src/memory/MemoryGenerationHold.ts is not lifted.
        "src/server/driver.memory.test.ts",
        // v1 apps/server/src/orchestration-v2/Adapters/OpenCode2AdapterV2.testkit.ts is not lifted.
        "src/server/mcpRouting.test.ts",
      ] : []),
    ],
    hookTimeout: 60_000,
    // M-0 (pen-cc-01 r1 finding 1): goat2 does not apply v1's @cursor/sdk@1.2.0 / @muse-code/sdk@1.4.6 patches, because
    // pnpm would patch goat2's apps/engine-helper copies too. These two tests check behavior only those patches add
    // (Cursor CLI attribution config; Muse onProcessExit), so they are left out by name. Listed NOT RUN in docs/lanes/PART9.md.
    ...(packageName === "provider-cursor" ? { testNamePattern: /^(?!.*honors the user's Cursor CLI attribution preferences)/ } : {}),
    ...(packageName === "provider-muse" ? { testNamePattern: /^(?!.*observes native host exit while the SDK still waits for a detached stdout holder)/ } : {}),
    testTimeout: 60_000,
    allowOnly: !process.env.CI,
    retry: 0,
    fakeTimers: { toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "setImmediate", "clearImmediate", "Date", "performance", "requestAnimationFrame", "cancelAnimationFrame", "requestIdleCallback", "cancelIdleCallback"] },
    setupFiles: ["longTempDir.ts", "providerEnv.ts", "gitEnv.setup.ts"].map((file) => fileURLToPath(new URL(`./shared/src/testing/${file}`, import.meta.url))),
    globalSetup: [fileURLToPath(new URL("../../scripts/lib/node-runtime.ts", import.meta.url)), fileURLToPath(new URL("./shared/src/testing/gitConfigGuard.ts", import.meta.url))],
  },
};
