// The demo host's Codex folder (#7315): what list_codex_threads and import_codex_threads answer in demos and tests.
import type { ClientFrame, CodexCatalog, CodexCatalogProject, CodexCatalogThread, CodexImportReport } from "@goat2/contracts-rs";

const session = (n: number) => "019a0000-0000-7000-8000-" + String(n).padStart(12, "0");

const PROJECTS: ReadonlyArray<CodexCatalogProject> = [
  { key: "goat", title: "goat", folder: "/Users/you/Developer/goat", exists: true, projectId: null },
  { key: "site", title: "marketing-site", folder: "/Users/you/Developer/marketing-site", exists: true, projectId: null },
  { key: "old", title: "old-prototype", folder: "/Users/you/Developer/old-prototype", exists: false, projectId: null },
];
const TITLES: ReadonlyArray<readonly [string, string | null, boolean]> = [
  ["Fix the login redirect", "goat", false],
  ["Speed up the test suite", "goat", false],
  ["Rename the settings pages", "goat", true],
  ["Rewrite the pricing page", "site", false],
  ["Add a cookie notice", "site", false],
  ["Try a canvas renderer", "old", true],
  ["Explain this regular expression", null, false],
  ["Plan a trip to Jeju", null, false],
];

export class FakeCodex {
  private threads: CodexCatalogThread[] = TITLES.map(([title, projectKey, archived], index) => ({
    id: session(index + 1), title, projectKey, archived, sizeBytes: 40_000 + index,
    updatedAt: new Date(Date.UTC(2026, 11, 20 - index, 9)).toISOString(),
  }));
  private imported = 0;

  list(frame: Extract<ClientFrame, { type: "list_codex_threads" }>): CodexCatalog {
    const threads = this.threads.filter((t) => frame.archived === undefined || t.archived === frame.archived);
    const keys = new Set(threads.map((t) => t.projectKey));
    return {
      homeFound: true, threads, projects: PROJECTS.filter((p) => keys.has(p.key)), next: null,
      alreadyImported: this.imported, recentlyDeleted: 0,
      leftOut: { subagents: 214, automated: 12, otherApps: 3, inGoat: 0, unreadable: 0 },
    };
  }

  import(frame: Extract<ClientFrame, { type: "import_codex_threads" }>): CodexImportReport {
    const wanted = new Set(frame.threadIds);
    const found = this.threads.filter((t) => wanted.has(t.id));
    this.threads = this.threads.filter((t) => !wanted.has(t.id));
    this.imported += found.length;
    return {
      imported: found.length, alreadyPresent: 0, runsImported: found.length * 3, itemsImported: found.length * 12, itemsSkipped: 0,
      projectsCreated: new Set(found.flatMap((t) => PROJECTS.filter((p) => p.exists && p.key === t.projectKey).map((p) => p.key))).size,
      problems: frame.threadIds.filter((id) => !found.some((t) => t.id === id)).map((id) => ({ id, reason: "not_found" })),
      notReached: [],
    };
  }
}
