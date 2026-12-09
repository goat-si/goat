// Demo workspace for the fake host (lane P3-F): a small project tree served through the same frames as
// goat2-host's files module (workspace_list_entries, subscribe_workspace). Any cwd shows this tree.
import type { CommandValue, WorkspaceEntry } from "./wire.ts";

const DEMO_FILES = [
  ".gitignore",
  "README.md",
  "package.json",
  "tsconfig.json",
  "docs/design.md",
  "docs/screens/home.png",
  "src/main.tsx",
  "src/App.tsx",
  "src/styles.css",
  "src/lib/format.ts",
  "src/lib/format.test.ts",
  "src/data/sample.csv",
  "node_modules/react/package.json",
  "dist/index.js",
];
const IGNORED_ROOTS = new Set(["node_modules", "dist"]);

/** v1 ProjectListEntriesResult for one folder of the demo tree; undefined when the folder does not exist. */
export function demoListing(directoryPath: string): NonNullable<CommandValue["workspaceListing"]> | undefined {
  const prefix = directoryPath === "" ? "" : directoryPath + "/";
  if (directoryPath !== "" && !DEMO_FILES.some((f) => f.startsWith(prefix))) return undefined;
  const seen = new Map<string, WorkspaceEntry>();
  for (const file of DEMO_FILES) {
    if (!file.startsWith(prefix)) continue;
    const rest = file.slice(prefix.length);
    const slash = rest.indexOf("/");
    const name = slash === -1 ? rest : rest.slice(0, slash);
    const path = prefix + name;
    if (seen.has(path)) continue;
    const slashInPath = path.indexOf("/");
    const ignored = IGNORED_ROOTS.has(slashInPath === -1 ? path : path.slice(0, slashInPath));
    seen.set(path, { path, kind: slash === -1 ? "file" : "directory", ...(ignored ? { ignored: true } : {}) });
  }
  const entries = [...seen.values()].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return { entries, truncated: false };
}

/** Folders of the demo tree that exist (for subscribe_workspace's watching/failed split). */
export function demoFolderExists(directoryPath: string): boolean {
  return directoryPath === "" || demoListing(directoryPath) !== undefined;
}

/** Names in the demo tree matching a query (the fake host's \`workspace_search_entries\`): every query word
 * in the path, git-ignored entries left out like the real host, shortest path first. */
export function demoSearchEntries(
  query: string,
  limit: number,
  kind?: "file" | "directory",
): NonNullable<CommandValue["workspaceSearchEntries"]> {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const all = new Map<string, "file" | "directory">();
  for (const file of DEMO_FILES) {
    const parts = file.split("/");
    if (IGNORED_ROOTS.has(parts[0] ?? "")) continue;
    for (let i = 1; i < parts.length; i++) all.set(parts.slice(0, i).join("/"), "directory");
    all.set(file, "file");
  }
  const matched = [...all]
    .filter(([path, k]) => (kind === undefined || k === kind) && words.every((w) => path.toLowerCase().includes(w)))
    .sort(([a], [b]) => a.length - b.length || (a < b ? -1 : a > b ? 1 : 0));
  return {
    entries: matched.slice(0, limit).map(([path, k]) => ({ path, kind: k })),
    truncated: matched.length > limit,
  };
}
