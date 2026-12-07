export interface RequiredContext { readonly name: string; readonly appId: number | null }
export interface CheckApp { readonly name: string; readonly url: string | null; readonly appId: number }
export interface RequiredPolicy { readonly state: "complete" | "incomplete" | "unknown"; readonly contexts: RequiredContext[]; readonly checkApps: CheckApp[] }
export interface PolicyPage {
  readonly base: string;
  readonly protection: ReadonlyArray<{ readonly context: string; readonly appId: number | null }>;
  readonly rules: ReadonlyArray<{ readonly context: string; readonly appId: number | null }>;
  readonly hasNextPage: boolean;
  readonly endCursor: string | null;
  readonly checkApps?: ReadonlyArray<CheckApp>;
  readonly incomplete?: boolean;
}

const empty = (state: RequiredPolicy["state"]): RequiredPolicy => ({ state, contexts: [], checkApps: [] });
const validName = (name: unknown): name is string => typeof name === "string" && !!name && name === name.trim() && Buffer.byteLength(name, "utf8") <= 256 && !/\p{Cc}/u.test(name);
const validApp = (id: unknown): id is number | null => id === null || (typeof id === "number" && Number.isSafeInteger(id) && id > 0 && id <= 0xffff_ffff);

/** A failed or bounded policy read never presents a partial list as complete. */
export async function readRequiredPolicy(fetchPage: (cursor: string | null) => Promise<PolicyPage>, base: string, maxPages = 4): Promise<RequiredPolicy> {
  const entries = new Map<string, RequiredContext>();
  const cursors = new Set<string>();
  let cursor: string | null = null;
  let apps: CheckApp[] = [];
  for (let index = 0; index < maxPages; index++) {
    let page: PolicyPage;
    try { page = await fetchPage(cursor); } catch { return empty(index === 0 ? "unknown" : "incomplete"); }
    if (!page || page.base !== base || !Array.isArray(page.protection) || !Array.isArray(page.rules) || typeof page.hasNextPage !== "boolean") return empty(index === 0 ? "unknown" : "incomplete");
    if (page.incomplete === true) return empty("incomplete");
    if (page.protection.length > 100 || page.rules.length > 100) return empty("incomplete");
    if (index === 0 && page.checkApps !== undefined) {
      if (!Array.isArray(page.checkApps) || page.checkApps.length > 100 || page.checkApps.some((app) => !validName(app.name) || !validApp(app.appId) || app.appId === null || !(app.url === null || typeof app.url === "string" && app.url.length <= 4096))) return empty("unknown");
      apps = [...page.checkApps];
    }
    for (const entry of [...page.protection, ...page.rules]) {
      if (!validName(entry.context) || !validApp(entry.appId)) return empty("unknown");
      entries.set(JSON.stringify([entry.context, entry.appId]), { name: entry.context, appId: entry.appId });
      if (entries.size > 100) return empty("incomplete");
    }
    if (!page.hasNextPage) return { state: "complete", contexts: [...entries.values()], checkApps: apps };
    if (!page.endCursor || cursors.has(page.endCursor)) return empty("incomplete");
    cursors.add(page.endCursor);
    cursor = page.endCursor;
  }
  return empty("incomplete");
}
