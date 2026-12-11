// Tailwind 4 for the lifted v1 styles, then scope their output to [data-v1] (devlog 070 Revision A2.3). The lifted files
// live in src beside GOAT 2's own since Stage 3 PR-6 (devlog 2026-12-11-stage3-pr6-flatten-web-v1), so both steps
// name their files from v1-lift-manifest.json instead of a folder: GOAT 2's own CSS (src/app.css and the rest) has no
// Tailwind directives and is not in the manifest's css list, so both steps leave it as written.
import tailwindcss from "@tailwindcss/postcss";
import prefixSelector from "postcss-prefix-selector";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { scopeV1Selector } from "./v1-css-scope.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const manifest = JSON.parse(readFileSync(path.join(here, "v1-lift-manifest.json"), "utf8"));
const srcDir = path.join(here, "src");
// The one stylesheet that imports Tailwind (v1 index.css).
const tailwindEntry = path.join(srcDir, "index.css");
const exactFile = (file) =>
  new RegExp("^" + path.join(here, file).replace(/[.*+?^$\{\}()|[\]\\]/g, "\\$&").replace(/\\\\|\//g, "[\\\\/]") + "$");

/**
 * Tailwind scans exactly the lifted and seam files (the manifest), as its automatic source detection scanned the old
 * v1 folder, so GOAT 2 class names never become utilities: source(none) turns detection off for the entry stylesheet
 * and one @source per file replaces it. Vite inlines the stylesheet's @import "tailwindcss" before this plugin runs, so
 * source(none) goes on the inlined @tailwind utilities (or on the @import when PostCSS runs without Vite). The @source
 * paths are absolute with forward slashes, so they do not depend on which file an inlined rule came from.
 * @type {import("postcss").PluginCreator<void>}
 */
const liftedTailwindSources = () => ({
  postcssPlugin: "goat2-lifted-tailwind-sources",
  Once(root, { AtRule }) {
    const file = root.source?.input.file;
    if (!file || path.resolve(file) !== tailwindEntry) return;
    let switched = 0;
    root.walkAtRules((rule) => {
      if (rule.name === "import" && rule.params === '"tailwindcss"') rule.params = '"tailwindcss" source(none)';
      else if (rule.name === "tailwind" && rule.params === "utilities") rule.params = "utilities source(none)";
      else return;
      switched++;
    });
    // Vitest hands PostCSS an emptied stylesheet (it does not process CSS): no Tailwind entry, so nothing to scan.
    if (switched === 0) return;
    if (switched > 1) throw new Error("postcss.config.js: expected one Tailwind entry in src/index.css, found " + switched);
    for (const f of [...manifest.lifted, ...manifest.seam]) {
      root.append(new AtRule({ name: "source", params: JSON.stringify(path.join(here, f).split(path.sep).join("/")) }));
    }
  },
});
liftedTailwindSources.postcss = true;

export default {
  plugins: [
    liftedTailwindSources(),
    tailwindcss({ base: srcDir }),
    prefixSelector({ prefix: "[data-v1]", includeFiles: manifest.css.map(exactFile), transform: scopeV1Selector }),
  ],
};
