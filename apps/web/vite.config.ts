// React Compiler on, as in v1 (vite.config.ts:408 react({ compiler: true }) with oxc-transform-react ~0.152.0): lifted v1
// components allocate per render and rely on its memoization (PRD perf audit).
import react from "@vitejs/plugin-react";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { defineConfig, type Plugin } from "vite";
import pdfjsPkg from "pdfjs-dist/package.json" with { type: "json" };
import { chunkCycleGuardPlugin } from "./vite-plugin-chunk-cycle-guard.ts";
import { v1Aliases } from "./vite-plugin-v1.ts";

const webRoot = fileURLToPath(new URL(".", import.meta.url));
const repoRoot = path.resolve(webRoot, "../..");

// Settings > About's open-source notices (lane P6-A): v1's generator (scripts/lib/third-party-licenses.ts, as v1
// vite.config.ts:396-406) serves /third-party-licenses.json in dev and emits it into the build. GOAT 2 ships the web
// bundle only (the host is Rust; apps/desktop has no npm runtime dependencies). The generator is loaded by URL, as
// apps/mobile/metro.config.js does, so this config's typecheck does not follow it into its vite-plus types. Notice files
// the config names at v1 paths (apps/web/src/...) are lifted under apps/web/src/v1/ (scripts/v1-lift.d/about.txt).
function goat2NoticeFilePath(configured: string): string {
  if (existsSync(path.join(repoRoot, configured)) || !configured.startsWith("apps/web/src/")) return configured;
  return `apps/web/src/v1/${configured.slice("apps/web/src/".length)}`;
}
async function thirdPartyLicenses(): Promise<Plugin> {
  const lib = (await import(pathToFileURL(path.join(repoRoot, "scripts/lib/third-party-licenses.ts")).href)) as {
    thirdPartyLicensesPlugin(options: {
      bundleName: string;
      configFile: string;
      packageManifests: ReadonlyArray<{ bundle: string; path: string }>;
      noticeFilePath: (configured: string) => string;
    }): Plugin;
  };
  return lib.thirdPartyLicensesPlugin({
    bundleName: "web",
    configFile: path.join(repoRoot, "third-party-licenses.config.json"),
    packageManifests: [{ bundle: "web", path: path.join(webRoot, "package.json") }],
    noticeFilePath: goat2NoticeFilePath,
  });
}

// Workers build as their own graph: lifted v1 workers (P3-F large-file viewer, largeText.worker.ts) resolve v1 paths too.
// P3-F PDF viewer, as v1 vite.config.ts:379 and :512-518: PDF.js wasm decoders are assets, kept under a fixed versioned
// name because PDF.js resolves its decoder modules and ICC data relative to wasmUrl.
export default defineConfig({
  plugins: [v1Aliases(webRoot), chunkCycleGuardPlugin(), react({ compiler: true }), thirdPartyLicenses()],
  worker: { format: "es", plugins: () => [v1Aliases(webRoot)] },
  assetsInclude: ["**/*.wasm"],
  build: {
    rolldownOptions: {
      output: {
        assetFileNames: (asset) =>
          asset.originalFileNames.some((path) => /[/\\]pdfjs-dist[/\\]wasm[/\\]/.test(path))
            ? `assets/pdfjs-${pdfjsPkg.version}/[name][extname]`
            : "assets/[name]-[hash][extname]",
        codeSplitting: {
          groups: [
            {
              name: "vendor-react",
              priority: 100,
              test: /[/\\]node_modules[/\\](?:react|react-dom|scheduler|use-sync-external-store)[/\\]/,
            },
            {
              name: "vendor-effect",
              priority: 95,
              test: /[/\\]node_modules[/\\](?:effect|@effect[/\\][^/\\]+)[/\\]/,
            },
            {
              name: "vendor-base-ui",
              priority: 90,
              test: /[/\\]node_modules[/\\](?:@base-ui[/\\][^/\\]+|@floating-ui[/\\][^/\\]+|tabbable)[/\\]/,
            },
            {
              name: "vendor-editor",
              priority: 85,
              test: /[/\\]node_modules[/\\](?:@tiptap[/\\][^/\\]+|prosemirror-[^/\\]+)[/\\]/,
            },
            {
              name: "vendor-markdown",
              priority: 80,
              test: /[/\\]node_modules[/\\](?:react-markdown|remark-[^/\\]+|rehype-[^/\\]+|unified|mdast-[^/\\]+|hast-[^/\\]+|micromark[^/\\]*|parse5[^/\\]*|dompurify|unbash)[/\\]/,
            },
            {
              name: "vendor-ui-utils",
              priority: 75,
              test: /[/\\]node_modules[/\\](?:@legendapp[/\\][^/\\]+|@dnd-kit[/\\][^/\\]+|zustand|gt-react|tailwind-merge|class-variance-authority)[/\\]/,
            },
            {
              name: "v1-contracts",
              priority: 70,
              test: /[/\\]src[/\\]v1[/\\]packages[/\\]contracts[/\\]/,
            },
            {
              name: "v1-icons",
              priority: 60,
              test: /[/\\]src[/\\]v1[/\\]components[/\\](?:solar[/\\]|Icons\.tsx$)/,
            },
            {
              name: "i18n-locales",
              priority: 55,
              test: /[/\\]src[/\\]i18n[/\\]translations[/\\]/,
            },
          ],
        },
      },
    },
  },
  server: { port: 5733 },
});
