// React Compiler on, as in v1 (vite.config.ts:408 react({ compiler: true }) with oxc-transform-react ~0.152.0): lifted v1
// components allocate per render and rely on its memoization (PRD perf audit).
import react from "@vitejs/plugin-react";
import { createHash } from "node:crypto";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { defineConfig, type Plugin } from "vite";
import pdfjsPkg from "pdfjs-dist/package.json" with { type: "json" };
import { chunkCycleGuardPlugin } from "./vite-plugin-chunk-cycle-guard.ts";
import { entryIsolationPlugin } from "./vite-plugin-entry-isolation.ts";
import { officePackAssetsPlugin, officePackEnginePlugin } from "./vite-plugin-office-packs.ts";
import { pureContractsPlugin } from "./vite-plugin-pure-contracts.ts";
import { LIFTED_OPTIMIZE_DEPS, webAlias } from "./vite-resolve.ts";
import {
  DOC_VIEWER_HEADER_CSP,
  DOC_VIEWER_PERMISSIONS_POLICY,
  DOC_VIEWER_SHELL_PATH,
} from "@goat2/client/doc-viewer-sandbox";

const webRoot = fileURLToPath(new URL(".", import.meta.url));
const repoRoot = path.resolve(webRoot, "../..");

// Settings > About's open-source notices (lane P6-A): v1's generator (scripts/lib/third-party-licenses.ts, as v1
// vite.config.ts:396-406) serves /third-party-licenses.json in dev and emits it into the build. GOAT 2 ships the web
// bundle only (the host is Rust; apps/desktop has no npm runtime dependencies). The generator is loaded by URL, as
// apps/mobile/metro.config.js does, so this config's typecheck does not follow it into its vite-plus types.
async function thirdPartyLicenses(): Promise<Plugin> {
  const lib = (await import(pathToFileURL(path.join(repoRoot, "scripts/lib/third-party-licenses.ts")).href)) as {
    thirdPartyLicensesPlugin(options: {
      bundleName: string;
      configFile: string;
      packageManifests: ReadonlyArray<{ bundle: string; path: string }>;
    }): Plugin;
  };
  return lib.thirdPartyLicensesPlugin({
    bundleName: "web",
    configFile: path.join(repoRoot, "third-party-licenses.config.json"),
    packageManifests: [{ bundle: "web", path: path.join(webRoot, "package.json") }],
  });
}

// Workers build as their own graph (P3-F large-file viewer, largeText.worker.ts) with the same resolve.alias.
// P3-F PDF viewer, as v1 vite.config.ts:379 and :512-518: PDF.js wasm decoders are assets, kept under a fixed versioned
// name because PDF.js resolves its decoder modules and ICC data relative to wasmUrl.
/**
 * Dev-only CSP helper: Vite's React Fast Refresh plugin injects an inline
 * `<script type="module">` preamble during `vite` dev serve. Hashing only the
 * dev-injected inline scripts keeps `script-src` free of `'unsafe-inline'` in
 * dev while leaving production `dist/index.html` strictly external-script-only.
 */
export function injectDevCspScriptHashes(html: string): string {
  const hashes: string[] = [];
  for (const match of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)) {
    const attrs = match[1] ?? "";
    const body = match[2] ?? "";
    if (/\bsrc\s*=/i.test(attrs) || body.length === 0) continue;
    const digest = createHash("sha256").update(body, "utf8").digest("base64");
    hashes.push(`'sha256-${digest}'`);
  }
  if (hashes.length === 0) return html;
  const hashSuffix = hashes.join(" ");
  return html.replace(/<meta\b[^>]*>/gi, (tag) => {
    if (!/\bhttp-equiv=["']Content-Security-Policy["']/i.test(tag)) return tag;
    return tag.replace(/\bcontent=(?:"([^"]*)"|'([^']*)')/i, (_full, dq: string | undefined, sq: string | undefined) => {
      const quote = dq !== undefined ? '"' : "'";
      const policy = dq ?? sq ?? "";
      const updatedPolicy = policy
        .split(";")
        .map((part) => {
          const trimmed = part.trim();
          if (!/^script-src(?:\s|$)/i.test(trimmed)) return part;
          const leading = part.slice(0, part.indexOf(trimmed));
          return `${leading}${trimmed} ${hashSuffix}`;
        })
        .join(";");
      return `content=${quote}${updatedPolicy}${quote}`;
    });
  });
}

function devCspInlineScriptHashesPlugin(): Plugin {
  return {
    name: "goat2-dev-csp-inline-script-hashes",
    apply: "serve",
    transformIndexHtml: {
      order: "post",
      handler: injectDevCspScriptHashes,
    },
  };
}

const LIVE_VISUAL_SHELL_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src blob: data:; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; webrtc 'block'; frame-ancestors 'self'; sandbox allow-scripts allow-forms";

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
        // The Files panel document viewer's shell (public/_headers /doc-viewer-shell.html): the zero-exfil policy.
        if (pathname === DOC_VIEWER_SHELL_PATH) {
          res.setHeader("Content-Security-Policy", DOC_VIEWER_HEADER_CSP);
          res.setHeader("Permissions-Policy", DOC_VIEWER_PERMISSIONS_POLICY);
          res.setHeader("Referrer-Policy", "no-referrer");
          res.setHeader("Cache-Control", "no-store");
        }
        // ART-UX: the hosted web's artifact frame shell (public/_headers /artifact-shell.html): the same policy.
        if (pathname === "/artifact-shell.html") {
          res.setHeader("Content-Security-Policy", LIVE_VISUAL_SHELL_CSP);
          res.setHeader("Permissions-Policy", ARTIFACT_FRAME_PERMISSIONS);
          res.setHeader("Cache-Control", "no-store");
        }
        next();
      });
    },
  };
}


// GOAT Artifacts P1-D demo route (fakeArtifacts.ts, scene "artifacts"): serves a demo artifact's HTML with the frame
// headers of goat2-host's /api/artifacts/render route (crates/goat2-host-assets artifact_render frame_headers), so the
// e2e loads a frame under the same policy: the Visualize sandbox CSP plus frame-ancestors naming the shell origin.
const ARTIFACT_FRAME_CSP = LIVE_VISUAL_SHELL_CSP.replace("; frame-ancestors 'self'", "");
const ARTIFACT_FRAME_PERMISSIONS =
  "accelerometer=(), autoplay=(), bluetooth=(), camera=(), clipboard-read=(), clipboard-write=(), display-capture=(), encrypted-media=(), fullscreen=(), gamepad=(), geolocation=(), gyroscope=(), hid=(), idle-detection=(), local-fonts=(), magnetometer=(), microphone=(), midi=(), payment=(), picture-in-picture=(), publickey-credentials-create=(), publickey-credentials-get=(), screen-wake-lock=(), serial=(), storage-access=(), usb=(), web-share=(), window-management=(), xr-spatial-tracking=()";

function demoArtifactRenderPlugin(): Plugin {
  const frames = new Map<string, { readonly html: string; readonly ancestor: string }>();
  return {
    name: "goat2-demo-artifact-render",
    apply: "serve",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const url = new URL(req.url ?? "/", "http://localhost");
        if (url.pathname === "/__goat2-demo/artifact-render" && req.method === "POST") {
          const chunks: Buffer[] = [];
          req.on("data", (chunk: Buffer) => chunks.push(chunk));
          req.on("end", () => {
            try {
              const body = JSON.parse(Buffer.concat(chunks).toString("utf8")) as { html?: unknown; ancestor?: unknown };
              const ancestor = typeof body.ancestor === "string" && /^https?:\/\/[^/\s;]+$/.test(body.ancestor) ? body.ancestor : "'none'";
              const token = createHash("sha256").update(String(frames.size) + ":" + String(body.html)).digest("hex").slice(0, 32);
              frames.set(token, { html: typeof body.html === "string" ? body.html : "", ancestor });
              res.setHeader("Content-Type", "application/json");
              res.end(JSON.stringify({ token }));
            } catch {
              res.statusCode = 400;
              res.end();
            }
          });
          return;
        }
        const match = /^\/__goat2-demo\/artifact-render\/([0-9a-f]{32})\/index\.html$/.exec(url.pathname);
        if (!match) return next();
        const frame = frames.get(match[1] ?? "");
        res.setHeader("Cache-Control", "no-store");
        res.setHeader("X-Content-Type-Options", "nosniff");
        if (!frame || (req.method !== "GET" && req.method !== "HEAD")) {
          res.statusCode = 404;
          res.end();
          return;
        }
        res.statusCode = 200;
        res.setHeader("Content-Type", "text/html; charset=utf-8");
        res.setHeader("Content-Security-Policy", ARTIFACT_FRAME_CSP + "; frame-ancestors " + frame.ancestor);
        res.setHeader("Permissions-Policy", ARTIFACT_FRAME_PERMISSIONS);
        res.setHeader("Referrer-Policy", "no-referrer");
        res.end(req.method === "HEAD" ? undefined : frame.html);
      });
    },
  };
}

// Vite emits every `new URL("x.wasm", import.meta.url)` it sees before tree-shaking, so engines we
// never call (Office "lean" and preflight WASM) still ship in every archive. A hashed name can
// only be loaded by output that spells it; unhashed ones (PDF.js decoders) are looked up by name.
function dropUnreferencedAssetsPlugin(): Plugin {
  return {
    name: "goat2-drop-unreferenced-assets",
    apply: "build",
    enforce: "post",
    generateBundle(_options, bundle) {
      const files = Object.values(bundle);
      const candidates = files
        .filter(
          (file) =>
            file.type === "asset" &&
            /\.(?:wasm|m?js)$/.test(file.fileName) &&
            !file.names.some((name) => file.fileName.endsWith(`/${name}`)),
        )
        .map(({ fileName }) => ({
          fileName,
          name: fileName.slice(fileName.lastIndexOf("/") + 1),
          referencedBy: new Set<string>(),
        }));
      if (candidates.length === 0) return;

      const suffixLength = candidates.reduce((length, { name }) => Math.min(length, name.length), 12);
      const candidatesBySuffix = new Map<string, typeof candidates>();
      for (const candidate of candidates) {
        const suffix = candidate.name.slice(-suffixLength);
        const matches = candidatesBySuffix.get(suffix);
        if (matches) matches.push(candidate);
        else candidatesBySuffix.set(suffix, [candidate]);
      }

      const decoder = new TextDecoder();
      for (const file of files) {
        const content = file.type === "chunk" ? file.code : file.source;
        if (typeof content !== "string" && !/\.(?:m?js|css|html|json|webmanifest)$/.test(file.fileName)) continue;

        const source = typeof content === "string" ? content : decoder.decode(content);
        for (const match of source.matchAll(/\.(?:wasm|m?js)/g)) {
          const end = match.index + match[0].length;
          const matches = candidatesBySuffix.get(source.substring(end - suffixLength, end));
          for (const candidate of matches ?? []) {
            if (candidate.fileName !== file.fileName && source.endsWith(candidate.name, end)) {
              candidate.referencedBy.add(file.fileName);
            }
          }
        }
      }

      let removed = true;
      while (removed) {
        removed = false;
        for (const candidate of candidates) {
          const referenced = Array.from(candidate.referencedBy).some((fileName) => fileName in bundle);
          if (referenced || !(candidate.fileName in bundle)) continue;
          delete bundle[candidate.fileName];
          delete bundle[`${candidate.fileName}.map`];
          removed = true;
        }
      }
    },
  };
}

// @betteroffice/fonts-cjk lists each CJK face twice: whole (`<Face>.otf.zst`) and as progressive
// slices (`<Face>/...`), 27 MB each. Our Office previews hand the engines whole faces through
// `loadBundledFontBytes` and never a sliced provider, so only the whole files are ever fetched.
const CJK_SLICE_ENTRY = /^[ \t]*"[^"\n/]+\/[^"\n]*": \(\) => new URL\([^\n]*\),?[ \t]*$/gm;
function wholeCjkFontsOnlyPlugin(): Plugin {
  return {
    name: "goat2-whole-cjk-fonts-only",
    transform(code, id) {
      if (!/[/\\]@betteroffice[/\\]fonts-cjk[/\\]dist[/\\]index\.js$/.test(id)) return;
      const stripped = code.replace(CJK_SLICE_ENTRY, "");
      if (stripped === code) this.warn("found no CJK font slice entries to drop");
      return { code: stripped, map: null };
    },
  };
}

function spreadsheetWasmPlugin(): Plugin {
  return {
    name: "goat2-spreadsheet-wasm",
    enforce: "pre",
    transform(code, id) {
      // spreadsheet.worker.ts requests the full engine (png: true). Vite would otherwise
      // emit both binaries. Keep an explicit failure if a caller ever requests lean mode.
      if (!/[/\\]@betteroffice[/\\]xlsx[/\\]dist[/\\]/.test(id)) return;
      const lean = 'new URL("./generated/xlsx_wasm_lean_bg.wasm",import.meta.url)';
      if (!code.includes(lean)) return;
      return {
        code: code.replace(lean, '(() => { throw new Error("Lean spreadsheet engine is not bundled"); })()'),
        map: null,
      };
    },
  };
}

export default defineConfig({
  plugins: [
    chunkCycleGuardPlugin(),
    entryIsolationPlugin(),
    pureContractsPlugin(),
    dropUnreferencedAssetsPlugin(),
    wholeCjkFontsOnlyPlugin(),
    officePackEnginePlugin(),
    officePackAssetsPlugin({ hosted: process.env.VITE_GOAT2_HOSTED === "1" }),
    react({ compiler: true }),
    devCspInlineScriptHashesPlugin(),
    liveVisualShellHeadersPlugin(),
    demoArtifactRenderPlugin(),
    thirdPartyLicenses(),
  ],
  resolve: { alias: webAlias },
  optimizeDeps: { include: LIFTED_OPTIMIZE_DEPS, rolldownOptions: { plugins: [officePackEnginePlugin()] } },
  worker: {
    format: "es",
    // The diff pool sends pre-resolved grammars to workers. Specialize the library's worker
    // guard so the bundler can discard its unreachable second language catalog.
    rolldownOptions: { output: { charset: "ascii" }, transform: { define: { __DIFFS_WORKER__: "true" } } },
    plugins: () => [wholeCjkFontsOnlyPlugin(), spreadsheetWasmPlugin(), officePackEnginePlugin()],
  },
  assetsInclude: ["**/*.wasm", "**/*.glb"],
  build: {
    rolldownOptions: {
      output: {
        // Pure ASCII keeps every emitted JS chunk in V8's 1-byte SeqOneByteString representation.
        charset: "ascii",
        assetFileNames: (asset) =>
          asset.originalFileNames.some((path) => /[/\\]pdfjs-dist[/\\]wasm[/\\]/.test(path))
            ? `assets/pdfjs-${pdfjsPkg.version}/[name][extname]`
            : "assets/[name]-[hash][extname]",
      },
    },
  },
  server: { port: 5733 },
});
