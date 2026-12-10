// Test-only resolve hook for the GitHub contract recorder: packages/v1/shared imports
// `@goat2/client` (moved there in #5086), which this package does not depend on. Map the package and
// its exports to the workspace sources so the real helper can run under Node.
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";

const root = path.resolve(import.meta.dirname, "../../../../packages/goat2-client");
const manifest = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8")) as {
  exports: Record<string, { import: string }>;
};
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "@goat2/client" || specifier.startsWith("@goat2/client/")) {
      const key = specifier === "@goat2/client" ? "." : "." + specifier.slice("@goat2/client".length);
      const target = manifest.exports[key]?.import;
      if (target === undefined) throw new Error(`Unmapped @goat2/client export ${specifier}`);
      return next(pathToFileURL(path.join(root, target)).href, context);
    }
    return next(specifier, context);
  },
});
