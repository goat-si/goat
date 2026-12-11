// Resolves imports inside apps/web/src/v1 through the hand-maintained alias map (src/v1/aliases.json) plus the
// hand-written seam answers for npm modules (src/v1/seam/npm-aliases.json), so lifted v1 files keep GOAT 1's import
// specifiers (devlog 070 Revision A2). Only importers under src/v1 are aliased: GOAT 2 code keeps the real packages (e.g.
// @base-ui/react/popover without the v1 portal root) and reaches v1 only through @v1/surfaces and the narrow entries
// below (V1_NARROW_ENTRIES). tsconfig.v1.paths.json carries the same map as TypeScript paths; scripts/check-v1-graph.mjs
// checks the three files agree and that every import of the v1 graph resolves under the rules below.
// Lifted v1 contracts, shared, client-runtime and pen-protocol files live once, in their workspace packages
// (packages/{contracts,shared,client-runtime,pen-protocol}), where aliases.json points. Files inside those packages are
// ordinary workspace code: Vite resolves their imports as Node does from their own package, the way the phone and their
// own tests load them (Stage 3 PR-5 removed the package bridges, devlog 2026-12-11-stage3-pr5-remove-package-bridges).
import { readFileSync } from "node:fs";
import path from "node:path";
import type { Plugin } from "vite";

// The narrow seam entries GOAT 2 code may import beside @v1/surfaces, each typed for GOAT 2 by a *.types.ts that
// apps/web/tsconfig.json maps it to (PART_HOT_W4.md §6). Files under src/v1/seam/goat2; src/v1/seam/npm-aliases.json
// lists the same targets for tsconfig.v1.paths.json.
const V1_NARROW_ENTRIES = new Map<string, string>([
  ["@v1/hint-tooltip", "HintTooltip.tsx"],
  ["@v1/solar", "solarEntry.ts"],
  ["@v1/rail-prefs", "railPrefsEntry.ts"],
  ["@v1/ui-helpers", "uiHelpersEntry.ts"],
]);

export function v1Aliases(webRoot: string): Plugin {
  const repoRoot = path.resolve(webRoot, "../..");
  const v1Dir = path.join(webRoot, "src", "v1") + path.sep;
  const mapFile = path.join(v1Dir, "aliases.json");
  const npmFile = path.join(v1Dir, "seam", "npm-aliases.json");
  let map: Record<string, string> = {};
  const load = () => {
    const npm = JSON.parse(readFileSync(npmFile, "utf8")) as Record<string, string>;
    delete npm["//"];
    const lifted = JSON.parse(readFileSync(mapFile, "utf8")) as Record<string, string>;
    map = { ...lifted, ...npm };
  };
  load();
  return {
    name: "goat2-v1-aliases",
    enforce: "pre",
    // Dependencies only lifted v1 code reaches (through the aliases above, so the dev-server scan finds them late) and
    // that pull in CommonJS (use-sync-external-store): pre-bundle them so the dev server serves ES modules. The
    // production build converts CommonJS itself.
    config: () => ({
      optimizeDeps: {
        include: [
          "@legendapp/list/react",
          "zustand/traditional",
          "zustand/react/shallow",
          "use-sync-external-store/shim",
          "use-sync-external-store/shim/with-selector",
          // P3-D Changes tab: found mid-run on a cold cache, they reloaded the page under the browser tests.
          "@pierre/diffs",
          "@pierre/diffs/react",
          "@pierre/diffs/worker",
          "@pierre/diffs/utils/getFiletypeFromFileName",
          "@pierre/diffs/utils/parsePatchFiles",
          "effect/reactivity/Atom",
          "@base-ui/react/field",
          "@base-ui/react/switch",
          "@base-ui/react/toggle-group",
          // P3-D line comments: the legacy context parser pulls these into the browser tests on a cold cache.
          "remark-parse",
          "unified",
        ],
      },
    }),
    configureServer(server) {
      server.watcher.add([mapFile, npmFile]);
      server.watcher.on("change", (f) => { if ([mapFile, npmFile].includes(path.resolve(f))) load(); });
    },
    resolveId(source, importer, options) {
      if (source === "@v1/surfaces") return path.join(v1Dir, "seam", "goat2", "surfaces.ts");
      const narrowEntry = V1_NARROW_ENTRIES.get(source);
      if (narrowEntry !== undefined) return path.join(v1Dir, "seam", "goat2", narrowEntry);
      // Vite and Rolldown pass ids with forward slashes on Windows too (D:/a/...), while v1Dir and the path.join
      // targets below use the OS separator (D:\a\...): resolve the importer to the OS form before comparing.
      const importerPath = importer ? path.resolve(importer.split("?")[0] ?? importer) : undefined;
      if (!importerPath?.startsWith(v1Dir)) return null;
      // perf.md #10: tighten MarkdownCodeBlock's 50MB highlight LRU cap to 16MB while keeping v1 lifts verbatim.
      if (
        source === "../../lib/lruCache" &&
        importerPath.endsWith(path.join("components", "chat", "MarkdownCodeBlock.tsx"))
      ) {
        return this.resolve(path.join(v1Dir, "seam", "lib", "highlightLruCache.ts"), importer, { ...options, skipSelf: true });
      }
      let target: string | undefined;
      const mapped = map[source];
      if (source.startsWith("~/")) {
        const rootAlias = map["~"];
        if (rootAlias === undefined) throw new Error('v1 aliases.json has no "~" entry');
        target = path.join(repoRoot, rootAlias, source.slice(2));
      } else if (mapped !== undefined) target = path.join(repoRoot, mapped);
      if (target !== undefined) return this.resolve(target, importer, { ...options, skipSelf: true });
      return null;
    },
  };
}
