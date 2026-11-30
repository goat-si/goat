// Test-only: resolves lifted v1 package imports for tests run directly by Node. Production
// resolves the same map at build time (vite.config.ts); both read src/v1Aliases.ts.
// Bare package imports from lifted files outside this package (apps/web/src/v1) resolve from
// this package, as the bundle's externals do at run time, so tests need only this package's
// install and never another workspace package's node_modules.
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { v1Aliases } from "../../src/v1Aliases.ts";
const root = path.resolve(import.meta.dirname, "../..");
const ownParent = pathToFileURL(path.join(root, "package.json")).href;
const bare = (specifier: string) =>
  !specifier.startsWith(".") && !specifier.startsWith("/") && !specifier.startsWith("#") && !/^[a-z][a-z0-9+.-]*:/i.test(specifier);
const outside = (parentURL: string | undefined) => {
  if (parentURL === undefined || !parentURL.startsWith("file:")) return false;
  const file = fileURLToPath(parentURL);
  // Installed packages resolve their own dependencies; only lifted sources are redirected.
  if (file.split(path.sep).includes("node_modules")) return false;
  const relative = path.relative(root, file);
  return relative.startsWith("..") || path.isAbsolute(relative);
};
registerHooks({
  resolve(specifier, context, next) {
    const target = v1Aliases[specifier];
    if (target !== undefined) return next(pathToFileURL(path.resolve(root, target)).href, context);
    if (specifier.startsWith("@goat/")) throw new Error(`Unmapped v1 package import ${specifier}`);
    if (bare(specifier) && outside(context.parentURL)) return next(specifier, { ...context, parentURL: ownParent });
    return next(specifier, context);
  },
});
