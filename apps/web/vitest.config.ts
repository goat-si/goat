import { playwright } from "@vitest/browser-playwright";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";
import { v1Aliases } from "./vite-plugin-v1.ts";

const ghostty = "src/v1/terminal/ghostty";

export default defineConfig({
  plugins: [v1Aliases(fileURLToPath(new URL(".", import.meta.url)))],
  assetsInclude: ["**/*.wasm"],
  resolve: {
    alias: [
      { find: "vite-plus/test", replacement: "vitest" },
      // The v1 key and ABI tests reach these fixtures from the original repo root.
      {
        find: /^\.\.\/\.\.\/\.\.\/\.\.\/\.\.\/native\/libghostty-vt\//,
        replacement: fileURLToPath(new URL("./src/v1/native/libghostty-vt/", import.meta.url)),
      },
    ],
  },
  test: {
    projects: [
      {
        extends: true,
        test: {
          name: "unit",
          include: ["src/**/*.test.{ts,tsx}"],
          exclude: ["src/**/*.browser.test.{ts,tsx}", "src/v1/{apps,hooks}/**"],
          environment: "node",
        },
      },
      {
        extends: true,
        plugins: [react({ compiler: true })], // as the app ships (vite.config.ts)
        test: {
          name: "browser",
          include: [`${ghostty}/*.browser.test.ts`, "src/v1/seam/**/*.browser.test.tsx"],
          browser: { enabled: true, headless: true, provider: playwright(), instances: [{ browser: "chromium" }] },
        },
      },
    ],
  },
});
