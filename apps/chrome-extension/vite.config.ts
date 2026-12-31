import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import { buildScriptCatalog } from "@goat2/browser-core/scriptCatalog";
import { generateTargetManifest } from "./src/browserTargets.ts";

const rootDir = fileURLToPath(new URL(".", import.meta.url));

const PAGE_SCRIPTS_MODULE = "virtual:goat2-page-scripts";

/** Puts the page scripts of packages/browser-core into the worker: an extension cannot read them at run time. */
export function pageScriptsPlugin(): Plugin {
  const resolvedId = "\0" + PAGE_SCRIPTS_MODULE;
  const dir = path.join(rootDir, "..", "..", "packages", "browser-core", "src", "page-scripts");
  return {
    name: "goat2-page-scripts",
    resolveId: (id) => (id === PAGE_SCRIPTS_MODULE ? resolvedId : null),
    load(id) {
      if (id !== resolvedId) return null;
      const catalog = buildScriptCatalog(
        (file) => {
          this.addWatchFile(path.join(dir, file));
          return fs.readFileSync(path.join(dir, file), "utf8");
        },
        (text) => createHash("sha256").update(text).digest("hex"),
      );
      return "export default " + JSON.stringify(catalog) + ";";
    },
  };
}

function emitExtensionAssetsPlugin(): Plugin {
  return {
    name: "goat2-chrome-extension-assets",
    closeBundle() {
      const distDir = path.join(rootDir, "dist");
      fs.mkdirSync(distDir, { recursive: true });

      // Copy static HTML + CSS pages into flat dist/ with strict CSP-compliant relative refs.
      const pages: ReadonlyArray<{ name: string; srcDir: string }> = [
        { name: "popup", srcDir: path.join(rootDir, "src", "popup") },
        { name: "options", srcDir: path.join(rootDir, "src", "options") },
      ];
      for (const page of pages) {
        fs.copyFileSync(
          path.join(page.srcDir, `${page.name}.html`),
          path.join(distDir, `${page.name}.html`),
        );
        fs.copyFileSync(
          path.join(page.srcDir, `${page.name}.css`),
          path.join(distDir, `${page.name}.css`),
        );
      }

      // Copy ONLY the four PNG bundle icons into dist/icons/ (never .svg sources or store-assets/)
      // and emit a dist-relative Chromium MV3 manifest.json via the shared generator.
      const iconsSrc = path.join(rootDir, "icons");
      const iconsDst = path.join(distDir, "icons");
      fs.mkdirSync(iconsDst, { recursive: true });
      const requiredIconSizes = [16, 32, 48, 128] as const;
      for (const size of requiredIconSizes) {
        const filename = `icon-${size}.png`;
        const srcPath = path.join(iconsSrc, filename);
        if (!fs.existsSync(srcPath)) {
          throw new Error(`Missing required extension icon: ${srcPath}`);
        }
        fs.copyFileSync(srcPath, path.join(iconsDst, filename));
      }

      const rootManifest = JSON.parse(
        fs.readFileSync(path.join(rootDir, "manifest.json"), "utf8"),
      ) as Record<string, unknown>;
      const distManifest = generateTargetManifest(rootManifest, "chromium", {
        distRelative: true,
      });
      fs.writeFileSync(
        path.join(distDir, "manifest.json"),
        `${JSON.stringify(distManifest, null, 2)}\n`,
      );
    },
  };
}

export default defineConfig({
  root: rootDir,
  base: "./",
  publicDir: false,
  build: {
    outDir: path.join(rootDir, "dist"),
    emptyOutDir: true,
    target: ["chrome125", "firefox128", "safari17"],
    sourcemap: false,
    minify: true,
    rollupOptions: {
      input: {
        background: path.join(rootDir, "src", "background.ts"),
        popup: path.join(rootDir, "src", "popup", "popup.ts"),
        options: path.join(rootDir, "src", "options", "options.ts"),
      },
      output: {
        format: "es",
        entryFileNames: "[name].js",
        chunkFileNames: "chunks/[name].js",
        assetFileNames: "[name][extname]",
      },
    },
  },
  plugins: [pageScriptsPlugin(), emitExtensionAssetsPlugin()],
});
