// Moved to @goat2/client (Cut 2C): apps/mobile imports it from there; v1 callers keep this path.
export * from "@goat2/client/project-favicon";
import { PROJECT_FAVICON_EXTENSIONS } from "@goat2/client/project-favicon";

// Only v1 tests call this, so it stays with v1 instead of shipping in @goat2/client without a caller.
export function isProjectFaviconPath(path: string): boolean {
  const literalPath = path.toLowerCase();
  return PROJECT_FAVICON_EXTENSIONS.some((extension) => literalPath.endsWith(extension));
}
