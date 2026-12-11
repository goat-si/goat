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

// GOAT 2 project logo (owner 2026-12-11): the demo goat and opencodex repositories keep their own logo (goat's in
// public/, the GOAT 32px app icon from assets/goat2/goat2-32.png; opencodex's at the root), so their project rows show
// it; every other demo project has none and shows the folder. Served as data: URLs.
const DEMO_PROJECT_LOGOS: Readonly<Record<string, { readonly path: string; readonly dataUrl: string }>> = {
  "/Users/jun/code/goat": {
    path: "public/favicon.png",
    dataUrl: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAFH0lEQVR4nMVXzU9cVRT/3ffezADyMcyQGRwhwA676IKdpHRqq1ILiSuKmNbggkg0URIX6H+ATRrsuhKDlSmURW2iKygWMWCwblyQsAI0GZyhDDBUnK831/zuzCPjMAyjop7kJu/d8/E759xzzntXIEM6ANPr9TZrmu09KdENyCYANgAC/4wkgCSAnwHxlZTJW6FQaN3CFNaDx/Nsn67rnwghPFJKcJ0mCSHUklKGTdMcCoc37xJbRef1+q7quj6VBTYBaKcQeT4xorQQQqcjpmn2hkLBe8Ln8zWm0/hJCK1GSpnOZuTfJFMIoUkp9zRNntXSaXwghOYsFZze/x1eDunEEkI4ia0B4rVserRSwBOJxLF88kp0gliS2HxokFJSq6gmDSeTKTQ2NhQE4R55qVSqFCdEFrOBDhgokUwzhbGxMfT1vY7d3V0YhqEWn7lHHh34C2SI+vrnTuw3XddVepubmzE//w2i0Sja289hezui+G63C4uL36G6uhp+/4tYX1+H3W5npZ/sAYoQU6lpGpLJJLa2wmhtbVXOOJ1OTE4GEI/HlZzD4VB7lC8rK1OyHo8XNpsN6XS66EwxjmMQmBEwvS0tLbh8uRN+/3lljNloa2uDrmfq1jTTODg4UFH397+JlpZmPH78I9bW1lRW6DQdKRhkfYEjIHgsFofdbsPQ0PvKqNfrVbynT39TkeYbpA6dq6x8Rr2HQiGMj3+O0dFbKoPMUiEnRL4DNMTU1tbWYnz8M7S3v6CcsdqPIJThyiUa57I6gNkoK3NgcXEJ/f1vIRLZKeiEKJQBVvL09D1cuHD+UJHArHgaTaVMxGKxQzDyePaGoStnrVZkIC5XLR49+hY9PVeV/pFsI4d4Vvv7++jsfAV+fwf29qLqDFkLVI5EIhge/gjLyz8cRsPF5+XlZcWjDGWpQ13aoC3apG1iHOuAyHwk0NCQGTas4jt3vlAFxsjn5uZw48YIJiYmYLMZKnIuPk9MBBSPMpSlDnVpg7Zok7bzh5SR+0KBqqoq3L//JSorKzE/P6/O+vr1a4q/ufmritYqyNz24h55lCHV1dVhcnISgUAAfr9f2aTt/Nlg5L5Y57yzs4ORkY9xcPA7ent7DvlsSZ6rz+c7cpbcI48yWWtwuVyYmprG0tL3qKioULbzZ4KRb8hywu12w27fRzgcVm1Ez5kJ7nd3d6lis86Tz11dXbh5cxRXrryKeDyhaoO6TmeNipw2Cg0kcdwotuqBns/NzR5G7XDY/1TpuU7z7AlOCgaDuHjxJVULdPS4aagV3M0aZQFxoMzOzipgGotG94988fjMPfIoQ9mZmVmlSxvFRrEo9jHKTMQYmpqa8PDhjOp1AuUPIYuYdmaCOpcuvYyNjQ2lc9wYLpoBy2B5eTlWV1cxPPwhyss5bAzlhNWC1uIeeZShLHWoWwz8RAdIrAOO5UDgLgYH30EiEUdNTbVqOZ4tF5+5x3E9OPiukqVOKZ9jUcr/AIlAbM8zZ57HwMAAOjrOwePxKF44vIWFhQXcvv0pVlZWSga3HEiW+ldEJ1hkPGP2eF2dW+0/ebKtRjDPm11TKjg/O3RgTQjRlK3UE3/mWIBW1fMfkcRRbA2Zk848SzJ7SdnQAPkgC1ySJgEYIR1hu3FZPy8lgiszGUz54H+8mKT3NA1ntWAw+IuUeFtkSN0Ts/eE0yaZBefVTBCT2GxDnXe0VCr1Bgta0zQlcNrotEnbxCAWMQ8vp//N9VxsAPg6/3r+B2OQ2iLeps0AAAAAAElFTkSuQmCC",
  },
  "~/Developer/opencodex": {
    path: "favicon.png",
    dataUrl: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAABlElEQVR42u2bQWrDMBBFfYWeJCcovkDBN4gv0nW2PpKPUOiiu+DcQF0UsimomlJBMRjb0Qj5a/7Ah0BI0Dw00oykaZoN9nT+aIOGoDHIBfkDyv2NT8bZNhoW/qgPmg7q8Jpk3P2jjp+C3kAdn0v8OO1xvjvwNE8Jj26r875idWvT3lUOwC2GQ0Uxv7omLK323pD6OYDJGIBpnuR4g2ojgMEogCECGI0CGCMAZxSAiwC8VREAASgBeH69/socAHH6/Xb30eQzEohkAP+dj/b59Q0DIQmAOLlkKBCyAUCBkCUEkCCoLILiJCoElW0QGYJqHoAIQTUTRISgngqjQchSCyBByFYMoUDIWg0iQMheDm+BIMlU1ecBWyCUmgUEwBDgIshtkIkQU2EWQyyHizsv371cbrukAbP4kdj8XmGvpd5DFD8UTXFeI5Eqeiy+9vs99ugsKHoxAg9A42oMOgQ0LkfhF0Gt63HYbZAPJCoBYP6VmPl3guZfitp+K2z+tTj7Bdgxwp4hdo2xb5Cdo+wdZve4VfsB8i09S1VkcxMAAAAASUVORK5CYII=",
  },
};

/** The demo tree of one workspace: the shared files, plus that repository's logo when it has one. */
export function demoProjectListing(cwd: string, directoryPath: string): NonNullable<CommandValue["workspaceListing"]> | undefined {
  const logo = DEMO_PROJECT_LOGOS[cwd.replace(/\/+$/u, "")];
  return demoListing(directoryPath, logo ? [...DEMO_FILES, logo.path] : DEMO_FILES);
}

/** The demo asset URL of a repository logo (the fake host's `workspace_asset_url` for exactly that file), else null. */
export function demoProjectLogoUrl(cwd: string, relativePath: string): string | null {
  const logo = DEMO_PROJECT_LOGOS[cwd.replace(/\/+$/u, "")];
  return logo && logo.path === relativePath ? logo.dataUrl : null;
}

/** v1 ProjectListEntriesResult for one folder of the demo tree; undefined when the folder does not exist. */
export function demoListing(directoryPath: string, files: ReadonlyArray<string> = DEMO_FILES): NonNullable<CommandValue["workspaceListing"]> | undefined {
  const prefix = directoryPath === "" ? "" : directoryPath + "/";
  if (directoryPath !== "" && !files.some((f) => f.startsWith(prefix))) return undefined;
  const seen = new Map<string, WorkspaceEntry>();
  for (const file of files) {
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

/** A host folder outside every workspace (scene "bot-file-links"), listed as the host lists one: entry paths relative to
 * `root` when the folder is listed as its own root, else absolute. */
export function demoHostListing(files: Readonly<Record<string, string | null>>, directoryPath: string, root?: string): NonNullable<CommandValue["workspaceListing"]> | undefined {
  const dir = directoryPath.replace(/\/+$/u, "");
  const base = root === undefined ? "" : root.replace(/\/+$/u, "") + "/";
  const entries = new Map<string, WorkspaceEntry>();
  for (const file of Object.keys(files)) {
    if (!file.startsWith(dir + "/")) continue;
    const rest = file.slice(dir.length + 1);
    const slash = rest.indexOf("/");
    const absolute = dir + "/" + (slash === -1 ? rest : rest.slice(0, slash));
    const path = base !== "" && absolute.startsWith(base) ? absolute.slice(base.length) : absolute;
    if (!entries.has(path)) entries.set(path, { path, kind: slash === -1 ? "file" : "directory" });
  }
  if (entries.size === 0) return undefined;
  return { entries: [...entries.values()].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0)), truncated: false };
}

/** What a host path names in that demo table: a text file, a binary file, a folder, or nothing. */
export function demoHostEntry(files: Readonly<Record<string, string | null>>, path: string): { readonly kind: "text"; readonly contents: string } | { readonly kind: "binary" | "directory" } | undefined {
  const clean = path.replace(/\/+$/u, "");
  if (clean in files) {
    const contents = files[clean];
    return contents === null || contents === undefined ? { kind: "binary" } : { kind: "text", contents };
  }
  return Object.keys(files).some((file) => file.startsWith(clean + "/")) ? { kind: "directory" } : undefined;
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
