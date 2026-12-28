import { fileURLToPath } from "node:url";
import { defineConfig } from "vite-plus";

export default defineConfig({
  resolve: {
    alias: {
      "cloudflare:workers": fileURLToPath(new URL("./test/cloudflareWorkers.ts", import.meta.url)),
    },
  },
  test: {
    environment: "node",
    include: ["test/**/*.test.ts"],
    allowOnly: !process.env.CI,
    retry: 0,
    testTimeout: 60_000,
    // Each suite starts its own wrangler dev, which can take a while on a cold cache.
    hookTimeout: 120_000,
  },
});
