/** Parse only a job URL belonging to the requested repository and GitHub host. */
export function actionJobId(checkUrl: string, host: string, repository: string): string | null {
  let url: URL;
  try { url = new URL(checkUrl); } catch { return null; }
  if (url.protocol !== "https:" || url.username || url.password || url.host.toLowerCase() !== host.toLowerCase() || url.search || url.hash) return null;
  const parts = repository.split("/");
  const match = /^\/([^/]+)\/([^/]+)\/actions\/runs\/([1-9][0-9]*)\/job\/([1-9][0-9]*)\/?$/u.exec(url.pathname);
  if (parts.length !== 2 || match === null || match[1]?.toLowerCase() !== parts[0]?.toLowerCase() || match[2]?.toLowerCase() !== parts[1]?.toLowerCase()) return null;
  return match[4] ?? null;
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

/** Bound displayed lines independently of the transport byte cap. */
export function tailLog(log: string): string {
  const lines = log.split("\n");
  if (lines.at(-1) === "") lines.pop();
  return lines.slice(-200).join("\n");
}

interface LogReadInput {
  host: string;
  repository: string;
  checkUrl: string;
  headSha: string;
  rest: (path: string) => Promise<{ status: number; body: string; headers: Readonly<Record<string, string | undefined>> }>;
  location?: (path: string) => Promise<{ status: number; location?: string }>;
  storage: (url: string, init: RequestInit) => Promise<Response>;
  signal?: AbortSignal;
}

/** Read a job after checking its head. The caller supplies an authenticated, no-redirect location reader. */
export async function readCheckLog(input: LogReadInput): Promise<{ log: string | null; detail: string | null }> {
  const id = actionJobId(input.checkUrl, input.host, input.repository);
  if (id === null) return { log: null, detail: "not a GitHub Actions job" };
  const path = `repos/${input.repository.split("/").map(encodeURIComponent).join("/")}/actions/jobs/${id}`;
  const job = await input.rest(path);
  let head: unknown;
  try { head = (JSON.parse(job.body) as { head_sha?: unknown }).head_sha; } catch { /* invalid response */ }
  if (job.status !== 200 || head !== input.headSha || !input.headSha) return { log: null, detail: "job head does not match pull request" };
  if (!input.location) return { log: null, detail: "log unavailable" };
  const redirect = await input.location(`${path}/logs`);
  if (redirect.status !== 302 || !redirect.location) return { log: null, detail: "log unavailable or expired" };
  if (!allowedLogHost(redirect.location, input.host)) return { log: null, detail: "log storage refused" };
  try {
    const response = await input.storage(redirect.location, { method: "GET", redirect: "error", credentials: "omit", signal: input.signal ? AbortSignal.any([input.signal, AbortSignal.timeout(15_000)]) : AbortSignal.timeout(15_000) });
    if (!response.ok || !response.body) return { log: null, detail: "log unavailable or expired" };
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let size = 0;
    for (;;) {
      const part = await reader.read();
      if (part.done) break;
      size += part.value.byteLength;
      if (size > 4 * 1024 * 1024) { await reader.cancel(); return { log: null, detail: "log exceeds size limit" }; }
      chunks.push(part.value);
    }
    const decoder = new TextDecoder();
    const body = chunks.map((chunk) => decoder.decode(chunk, { stream: true })).join("") + decoder.decode();
    if (body.includes(redirect.location)) return { log: null, detail: "log unavailable" };
    return { log: tailLog(body), detail: null };
  } catch { return { log: null, detail: "log unavailable or expired" }; }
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
