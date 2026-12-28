// Office viewer packs at build time (devlog 2026-12-27-office-viewer-packs). The engines' WebAssembly and CJK fonts are not part
// of the web bundle: officePackEnginePlugin sends each request for one to the verified pack files (src/office-pack), and
// officePackAssetsPlugin serves or lists those files.
import path from "node:path";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";
import {
  officePackAssetName,
  officePackTag,
  packOfficePackFile,
  readOfficePackLock,
} from "../../scripts/release/office-packs.ts";

const webRoot = path.dirname(fileURLToPath(import.meta.url));
/** Where the page asks for pack files, on its own origin. apps/desktop relays it; the hosted build ships the files there. */
export const OFFICE_PACK_PATH = "office-packs/";
/** Set by src/office-pack/officePackFiles.ts in each engine worker. */
const RESOLVER = "globalThis.__goatOfficePackUrl";

const ENGINE_MODULE = /[/\\]@betteroffice[/\\](?:docx|xlsx|pptx|fonts-cjk)[/\\]dist[/\\].+\.m?js$|[/\\]@rhwp[/\\]core[/\\]rhwp\.js$/;
const ENGINE_ASSET = /new URL\(\s*["'](?:\.{1,2}\/(?:generated|assets)\/(?:[^"'\n]*\/)?)?([^"'\n/]+\.(?:wasm|zst|json))["']\s*,\s*import\.meta\.url\s*\)/g;

/** Runs in the page build, the worker build and dependency pre-bundling, so no mode loads an engine around the pack. */
export function officePackEnginePlugin() {
  return {
    name: "goat2-office-pack-engine",
    transform(code: string, id: string) {
      if (!ENGINE_MODULE.test(id.split("?")[0] ?? id) || !code.includes("import.meta.url")) return null;
      const routed = code.replace(ENGINE_ASSET, (_match, name: string) => `${RESOLVER}("${name}")`);
      return routed === code ? null : { code: routed, map: null };
    },
  } satisfies Plugin;
}

export function officePackAssetsPlugin(options: { readonly hosted: boolean }): Plugin {
  const lock = readOfficePackLock(path.join(webRoot, "office-packs.lock.json"));
  const files = Object.values(lock.files);
  return {
    name: "goat2-office-pack-assets",
    configureServer(server) {
      const packed = new Map<string, Uint8Array>();
      server.middlewares.use((req, res, next) => {
        const pathname = (req.url ?? "").split(/[?#]/, 1)[0] ?? "";
        if (!pathname.startsWith(`/${OFFICE_PACK_PATH}`)) return next();
        const name = pathname.slice(OFFICE_PACK_PATH.length + 1);
        const file = files.find((entry) => officePackAssetName(entry) === name);
        if (!file || req.method !== "GET") {
          res.statusCode = 404;
          res.end();
          return;
        }
        let body = packed.get(name);
        if (!body) packed.set(name, (body = packOfficePackFile(file, webRoot)));
        const start = Number(/^bytes=(\d+)-$/.exec(req.headers.range ?? "")?.[1] ?? 0);
        if (start > 0 && start < body.length) {
          res.statusCode = 206;
          res.setHeader("Content-Range", `bytes ${start}-${body.length - 1}/${body.length}`);
          body = body.subarray(start);
        }
        res.setHeader("Content-Type", "application/octet-stream");
        res.setHeader("Content-Length", String(body.length));
        res.end(body);
      });
    },
    generateBundle(_options, bundle) {
      // An engine asset outside the lock would only fail once a person opens a document, so it fails here.
      for (const output of Object.values(bundle)) {
        const source = output.type === "chunk" ? output.code : /\.m?js$/.test(output.fileName) ? output.source : "";
        const code = typeof source === "string" ? source : new TextDecoder().decode(source);
        for (const match of code.matchAll(/__goatOfficePackUrl\(["'`]([^"'`]+)["'`]\)/g)) {
          const name = match[1] ?? "";
          if (!Object.hasOwn(lock.files, name)) this.error(`${output.fileName} asks for ${name}, which apps/web/office-packs.lock.json does not list`);
        }
      }
      if (options.hosted) {
        for (const file of files) {
          this.emitFile({ type: "asset", fileName: OFFICE_PACK_PATH + officePackAssetName(file), source: packOfficePackFile(file, webRoot) });
        }
        return;
      }
      // What the desktop app may fetch, and from which release (apps/desktop/src/electron/officePackRelay.ts).
      const assets: Record<string, { tag: string }> = {};
      for (const [pack, { files: names }] of Object.entries(lock.packs)) {
        for (const name of names) {
          const file = lock.files[name];
          if (file) assets[officePackAssetName(file)] ??= { tag: officePackTag(lock, pack) };
        }
      }
      this.emitFile({ type: "asset", fileName: "office-packs.json", source: JSON.stringify({ schema: 1, assets }) });
    },
  };
}
