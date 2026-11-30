// React Compiler on, as in v1 (vite.config.ts:408 react({ compiler: true }) with oxc-transform-react ~0.152.0): lifted v1
// components allocate per render and rely on its memoization (PRD perf audit).
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import pdfjsPkg from "pdfjs-dist/package.json" with { type: "json" };
import { v1Aliases } from "./vite-plugin-v1.ts";

const webRoot = fileURLToPath(new URL(".", import.meta.url));

// Workers build as their own graph: lifted v1 workers (P3-F large-file viewer, largeText.worker.ts) resolve v1 paths too.
// P3-F PDF viewer, as v1 vite.config.ts:379 and :512-518: PDF.js wasm decoders are assets, kept under a fixed versioned
// name because PDF.js resolves its decoder modules and ICC data relative to wasmUrl.
export default defineConfig({
  plugins: [v1Aliases(webRoot), react({ compiler: true })],
  worker: { format: "es", plugins: () => [v1Aliases(webRoot)] },
  assetsInclude: ["**/*.wasm"],
  build: {
    rolldownOptions: {
      output: {
        assetFileNames: (asset) =>
          asset.originalFileNames.some((path) => /[/\\]pdfjs-dist[/\\]wasm[/\\]/.test(path))
            ? `assets/pdfjs-${pdfjsPkg.version}/[name][extname]`
            : "assets/[name]-[hash][extname]",
      },
    },
  },
  server: { port: 5733 },
});
