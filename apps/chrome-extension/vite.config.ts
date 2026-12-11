import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";

const rootDir = fileURLToPath(new URL(".", import.meta.url));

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

      // Copy generated icons into dist/icons/ and emit a dist-relative manifest.json
      // so both apps/chrome-extension/ and apps/chrome-extension/dist/ are loadable.
      const iconsSrc = path.join(rootDir, "icons");
      const iconsDst = path.join(distDir, "icons");
      fs.mkdirSync(iconsDst, { recursive: true });
      for (const size of [16, 32, 48, 128]) {
        const filename = `icon-${size}.png`;
        const srcPath = path.join(iconsSrc, filename);
        if (fs.existsSync(srcPath)) {
          fs.copyFileSync(srcPath, path.join(iconsDst, filename));
        }
      }

      const rootManifest = JSON.parse(
        fs.readFileSync(path.join(rootDir, "manifest.json"), "utf8"),
      ) as Record<string, unknown>;
      const distManifest: Record<string, unknown> = {
        ...rootManifest,
        background: {
          service_worker: "background.js",
          type: "module",
        },
        action: {
          ...(typeof rootManifest["action"] === "object" && rootManifest["action"] !== null
            ? (rootManifest["action"] as Record<string, unknown>)
            : {}),
          default_popup: "popup.html",
        },
        options_ui: {
          page: "options.html",
          open_in_tab: false,
        },
      };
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
    target: "chrome125",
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
  plugins: [emitExtensionAssetsPlugin()],
});
