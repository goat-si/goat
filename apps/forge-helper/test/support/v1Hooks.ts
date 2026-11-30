// Test-only: resolves lifted v1 package imports for tests run directly by Node. Production
// resolves the same map at build time (vite.config.ts); both read src/v1Aliases.ts.
import { registerHooks } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";

import { v1Aliases } from "../../src/v1Aliases.ts";
const root = path.resolve(import.meta.dirname, "../..");
registerHooks({
  resolve(specifier, context, next) {
    const target = v1Aliases[specifier];
    if (target !== undefined) return next(pathToFileURL(path.resolve(root, target)).href, context);
    if (specifier.startsWith("@goat/")) throw new Error(`Unmapped v1 package import ${specifier}`);
    return next(specifier, context);
  },
});
