/** Parse only a job URL belonging to the requested repository and GitHub host: its run and job ids. */
export function actionJob(checkUrl: string, host: string, repository: string): { run: string; job: string } | null {
  let url: URL;
  try { url = new URL(checkUrl); } catch { return null; }
  if (url.protocol !== "https:" || url.username || url.password || url.host.toLowerCase() !== host.toLowerCase() || url.search || url.hash) return null;
  const parts = repository.split("/");
  const match = /^\/([^/]+)\/([^/]+)\/actions\/runs\/([1-9][0-9]*)\/job\/([1-9][0-9]*)\/?$/u.exec(url.pathname);
  if (parts.length !== 2 || match === null || match[1]?.toLowerCase() !== parts[0]?.toLowerCase() || match[2]?.toLowerCase() !== parts[1]?.toLowerCase()) return null;
  const run = match[3], job = match[4];
  return run !== undefined && job !== undefined ? { run, job } : null;
}

/** The job id of an admitted job URL. */
export function actionJobId(checkUrl: string, host: string, repository: string): string | null {
  return actionJob(checkUrl, host, repository)?.job ?? null;
}

/** Storage receives no forge credential; URL admission is separate from HTTP transport. */
export function allowedLogHost(location: string, host: string): boolean {
  let url: URL;
  try { url = new URL(location); } catch { return false; }
  if (url.protocol !== "https:" || url.username || url.password || url.port) return false;
  const name = url.hostname.toLowerCase();
  const enterprise = host.toLowerCase();
  return name.endsWith(".actions.githubusercontent.com") || name.endsWith(".blob.core.windows.net") ||
    (enterprise !== "github.com" && name === enterprise);
}

/** Result budget well under the helper frame limit (server.ts MAX_FRAME_LENGTH), however long the lines. */
const TAIL_MAX_CHARS = 256 * 1024;

/** Bound displayed lines independently of the transport byte cap: the last 200 lines, then the last 256 KiB. */
export function tailLog(log: string): string {
  const lines = log.split("\n");
  if (lines.at(-1) === "") lines.pop();
  const tail = lines.slice(-200).join("\n");
  return tail.length > TAIL_MAX_CHARS ? tail.slice(tail.length - TAIL_MAX_CHARS) : tail;
}

interface LogReadInput {
  host: string;
  repository: string;
  checkUrl: string;
  headSha: string;
  rest: (path: string) => Promise<{ status: number; body: string; headers: Readonly<Record<string, string | undefined>> }>;
  metadata?: (path: string) => Promise<{ status: number; body: string; headers: Readonly<Record<string, string | undefined>> }>;
  location?: (path: string) => Promise<{ status: number; location?: string }>;
  storage: (url: string, init: RequestInit) => Promise<Response>;
  signal?: AbortSignal;
}

export interface CheckLogResult {
  log: string | null; detail: string | null;
  conclusion?: string; title?: string; summary?: string;
  annotations?: Array<{ level: string; message: string; path?: string; startLine?: number }>;
}

async function missingLog(input: LogReadInput, id: string, detail: string): Promise<CheckLogResult> {
  const fallback = { log: null, detail };
  const repo = input.repository.split("/").map(encodeURIComponent).join("/");
  const path = `repos/${repo}/check-runs/${id}`;
  try {
    const get = input.metadata ?? input.rest;
    const [run, annotations] = await Promise.all([get(path), get(`${path}/annotations?per_page=50`)]);
    if (run.status !== 200 || annotations.status !== 200) return fallback;
    const check = JSON.parse(run.body);
    const items = JSON.parse(annotations.body);
    if (!check || typeof check !== "object" || !Array.isArray(items)) return fallback;
    const bounded = (value: unknown, max: number) => typeof value === "string" ? value.slice(0, max) : undefined;
    const conclusion = bounded(check.conclusion, 128), title = bounded(check.output?.title, 4096), summary = bounded(check.output?.summary, 32768);
    const mapped = items.slice(0, 50).flatMap((item: unknown) => {
      if (!item || typeof item !== "object") return [];
      const a = item as Record<string, unknown>;
      const level = bounded(a.annotation_level, 128), message = bounded(a.message, 1024), path = bounded(a.path, 1024);
      if (level === undefined || message === undefined) return [];
      const startLine = typeof a.start_line === "number" && Number.isSafeInteger(a.start_line) && a.start_line > 0 && a.start_line <= 0xffffffff ? a.start_line : undefined;
      return [{ level, message, ...(path === undefined ? {} : { path }), ...(startLine === undefined ? {} : { startLine }) }];
    });
    return { ...fallback, ...(conclusion === undefined ? {} : { conclusion }), ...(title === undefined ? {} : { title }), ...(summary === undefined ? {} : { summary }), annotations: mapped };
  } catch { return fallback; }
}

/** Authenticated API-only read; redirects never receive the credential. */
export async function fetchCheckMetadata(apiBase: string, path: string, token: string, signal: AbortSignal, request: typeof fetch = fetch): Promise<{ status: number; body: string; headers: Record<string, string> }> {
  const response = await request(`${apiBase}/${path}`, { method: "GET", redirect: "error", credentials: "omit", headers: { Authorization: `Bearer ${token}`, Accept: "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28" }, signal: AbortSignal.any([signal, AbortSignal.timeout(15_000)]) });
  if (!response.ok || !response.body) return { status: response.status, body: "", headers: {} };
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const part = await reader.read();
    if (part.done) break;
    size += part.value.byteLength;
    if (size > 1024 * 1024) { await reader.cancel(); return { status: 413, body: "", headers: {} }; }
    chunks.push(part.value);
  }
  const decoder = new TextDecoder();
  return { status: response.status, body: chunks.map((part) => decoder.decode(part, { stream: true })).join("") + decoder.decode(), headers: {} };
}

/** Read a job after checking its head. The caller supplies an authenticated, no-redirect location reader. */
export async function readCheckLog(input: LogReadInput): Promise<CheckLogResult> {
  const admitted = actionJob(input.checkUrl, input.host, input.repository);
  if (admitted === null) return { log: null, detail: "not a GitHub Actions job" };
  const id = admitted.job;
  const path = `repos/${input.repository.split("/").map(encodeURIComponent).join("/")}/actions/jobs/${id}`;
  const job = await input.rest(path);
  let head: unknown, run: unknown;
  try { ({ head_sha: head, run_id: run } = JSON.parse(job.body) as { head_sha?: unknown; run_id?: unknown }); } catch { /* invalid response */ }
  // The job must be the one the check names (its run) and on the pull request's head.
  if (job.status !== 200 || head !== input.headSha || !input.headSha || String(run) !== admitted.run) return { log: null, detail: "job head does not match pull request" };
  if (!input.location) return missingLog(input, id, "log unavailable");
  const redirect = await input.location(`${path}/logs`);
  if (redirect.status !== 302 || !redirect.location) return missingLog(input, id, "log unavailable or expired");
  if (!allowedLogHost(redirect.location, input.host)) return { log: null, detail: "log storage refused" };
  try {
    const response = await input.storage(redirect.location, { method: "GET", redirect: "error", credentials: "omit", signal: input.signal ? AbortSignal.any([input.signal, AbortSignal.timeout(15_000)]) : AbortSignal.timeout(15_000) });
    if (!response.ok || !response.body) return missingLog(input, id, "log unavailable or expired");
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let size = 0;
    for (;;) {
      const part = await reader.read();
      if (part.done) break;
      size += part.value.byteLength;
      if (size > 4 * 1024 * 1024) { await reader.cancel(); return missingLog(input, id, "log exceeds size limit"); }
      chunks.push(part.value);
    }
    const decoder = new TextDecoder();
    const body = chunks.map((chunk) => decoder.decode(chunk, { stream: true })).join("") + decoder.decode();
    if (body.includes(redirect.location)) return { log: null, detail: "log unavailable" };
    return { log: tailLog(body), detail: null };
  } catch { return missingLog(input, id, "log unavailable or expired"); }
}

/** One authenticated API request; neither errors nor results expose the credential. */
export async function fetchLogLocation(apiBase: string, path: string, token: string, signal: AbortSignal,
  request: typeof fetch = fetch): Promise<{ status: number; location?: string }> {
  try {
    const response = await request(`${apiBase}/${path}`, { method: "GET", redirect: "manual", credentials: "omit",
      headers: { Authorization: `Bearer ${token}`, Accept: "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28" },
      signal: AbortSignal.any([signal, AbortSignal.timeout(15_000)]) });
    const location = response.status === 302 ? response.headers.get("location") : null;
    return location === null ? { status: response.status } : { status: response.status, location };
  } catch { throw new Error("GitHub log location request failed"); }
}
