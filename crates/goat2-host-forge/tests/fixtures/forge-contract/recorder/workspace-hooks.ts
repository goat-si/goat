// The helper's source-test resolver redirects lifted bare imports to its own package, which
// does not declare @goat2/client. Resolve that workspace package via its actual export map.
import { registerHooks } from "node:module";
import { readFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
const root = path.resolve(import.meta.dirname, "../../../../../..");
const directory = path.join(root, "packages/goat2-client");
const exports = JSON.parse(readFileSync(path.join(directory, "package.json"), "utf8")).exports;
registerHooks({ resolve(specifier, context, next) {
  if (specifier === "@goat2/client" || specifier.startsWith("@goat2/client/")) {
    const key = specifier === "@goat2/client" ? "." : `.${specifier.slice("@goat2/client".length)}`;
    const entry = exports[key];
    if (!entry) throw new Error(`Missing client export ${key}`);
    return next(pathToFileURL(path.join(directory, typeof entry === "string" ? entry : entry.import)).href, context);
  }
  return next(specifier, context);
} });
