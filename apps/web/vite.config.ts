// React Compiler on, as in v1 (vite.config.ts:408 react({ compiler: true }) with oxc-transform-react ~0.152.0): lifted v1
// components allocate per render and rely on its memoization (PRD perf audit).
import react from "@vitejs/plugin-react";
import { createHash } from "node:crypto";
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
/**
 * Dev-only CSP helper: Vite's React Fast Refresh plugin injects an inline
 * `<script type="module">` preamble during `vite` dev serve. Hashing only the
 * dev-injected inline scripts keeps `script-src` free of `'unsafe-inline'` in
 * dev while leaving production `dist/index.html` strictly external-script-only.
 */
function devCspInlineScriptHashesPlugin(): Plugin {
  return {
    name: "goat2-dev-csp-inline-script-hashes",
    apply: "serve",
    transformIndexHtml: {
      order: "post",
      handler(html) {
        const hashes: string[] = [];
        for (const match of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)) {
          const attrs = match[1] ?? "";
          const body = match[2] ?? "";
          if (/\bsrc\s*=/i.test(attrs) || body.length === 0) continue;
          const digest = createHash("sha256").update(body, "utf8").digest("base64");
          hashes.push(`'sha256-${digest}'`);
        }
        if (hashes.length === 0) return html;
        return html.replace(
          /(<meta\b[^>]*http-equiv=["']Content-Security-Policy["'][^>]*content=["'][^"']*\bscript-src\b)([^;"']*)/i,
          `$1$2 ${hashes.join(" ")}`,
        );
      },
    },
  };
}

const LIVE_VISUAL_SHELL_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src blob: data:; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'; sandbox allow-scripts allow-forms";

/**
 * Dev-only middleware: serves `/live-visual-shell.html` with its own zero-egress CSP header so
 * sandboxed live-visual iframes never inherit the parent document's `script-src 'self'`.
 */
function liveVisualShellHeadersPlugin(): Plugin {
  return {
    name: "goat2-live-visual-shell-headers",
    apply: "serve",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const pathname = (req.url ?? "").split(/[?#]/, 1)[0];
        if (pathname === "/live-visual-shell.html") {
          res.setHeader("Content-Security-Policy", LIVE_VISUAL_SHELL_CSP);
          res.setHeader("Cache-Control", "no-store");
        }
        next();
      });
    },
  };
}

export default defineConfig({
  plugins: [
    v1Aliases(webRoot),
    chunkCycleGuardPlugin(),
    react({ compiler: true }),
    devCspInlineScriptHashesPlugin(),
    liveVisualShellHeadersPlugin(),
    thirdPartyLicenses(),
  ],
  worker: { format: "es", plugins: () => [v1Aliases(webRoot)] },
  assetsInclude: ["**/*.wasm", "**/*.glb"],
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
