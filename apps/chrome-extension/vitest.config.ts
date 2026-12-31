import { defineConfig } from "vitest/config";
import { pageScriptsPlugin } from "./vite.config.ts";

export default defineConfig({
  plugins: [pageScriptsPlugin()],
  test: {
    environment: "node",
    include: ["src/__tests__/**/*.test.ts"],
  },
});
