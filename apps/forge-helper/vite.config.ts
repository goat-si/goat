import { builtinModules } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import { v1Aliases } from "./src/v1Aliases.ts";

const root = fileURLToPath(new URL(".", import.meta.url));
const testOnly = (file: string) => {
  const normalized = (file.split("?")[0] ?? file).replaceAll("\\", "/");
  return /(?:^|\/)source-control-testing\//.test(normalized) ||
    /(?:^|\/)shared\/src\/testing\//.test(normalized) ||
    /\.(?:test|testkit|spec)\.[cm]?[jt]sx?$/.test(normalized) ||
    normalized === path.join(root, "src/fake.ts").replaceAll("\\", "/");
};

function resolveV1(): Plugin {
  return {
    name: "forge-v1-aliases",
    enforce: "pre",
    async resolveId(source, importer, options) {
      if (!importer) return null;
      const from = importer.split("?")[0] ?? importer;
      const target = v1Aliases[source];
      if (source.startsWith("@goat/") && !target) {
        this.error(`Unmapped v1 package import ${source} in ${from}`);
      }
      const requested = target ? path.resolve(root, target) : source;
      const resolved = await this.resolve(requested, importer, { ...options, skipSelf: true });
      if (resolved && testOnly(resolved.id)) {
        this.error(`Test-only module in production build: ${source}`);
      }
      if (target && !resolved) this.error(`Unresolved v1 alias ${source}: ${requested}`);
      if (resolved) return resolved;
      return null;
    },
    generateBundle(_options, bundle) {
      for (const id of this.getModuleIds()) {
        if (testOnly(id)) this.error(`Test-only module in production bundle: ${id}`);
      }
      for (const output of Object.values(bundle)) {
        if (output.type !== "chunk") continue;
        for (const specifier of [...output.imports, ...output.dynamicImports]) {
          if (specifier.startsWith("@goat/")) this.error(`Unresolved v1 alias in production bundle: ${specifier}`);
        }
      }
    },
  };
}

// Node built-ins remain Node dependencies; do not use browser polyfills.
export default defineConfig({
  plugins: [resolveV1()],
  ssr: { target: "node", external: ["effect", "@effect/platform-node", "diff", ...builtinModules, ...builtinModules.map((name) => `node:${name}`)] },
  build: {
    ssr: path.join(root, "src/main.ts"),
    target: "node22",
    outDir: path.join(root, "dist"),
    rollupOptions: { output: { entryFileNames: "main.js" } },
  },
});
