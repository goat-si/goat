// Direct transport for the v1 GitLab API command shapes in GitLabPullRequestCli.ts:444-470.
// The caller validates the admitted project, PR, method and path before invoking this function.
import { setTimeout as delay } from "node:timers/promises";
const MAX_RESPONSE_BYTES = 8_000_000;

// Translate the v1 glab MR commands (gitLabActionArgs.ts:3-37) to GitLab's merge request API.
// API reference: https://docs.gitlab.com/api/merge_requests/ and /user/project/merge_requests/drafts/.
export async function gitLabDirectAction(origin: string, key: { repository: string; number: number }, args: readonly string[], token: string, signal: AbortSignal, fetcher: typeof fetch = fetch): Promise<string> {
  if (args[0] !== "mr" || args[2] !== String(key.number) || args[3] !== "--repo" || args[4] !== key.repository) throw new Error("GitLab request refused");
  const path = `projects/${encodeURIComponent(key.repository)}/merge_requests/${key.number}`;
  const send = (target: string, body: object) => gitLabDirectRequest(origin, target, "PUT", JSON.stringify(body), token, signal, fetcher);
  switch (args[1]) {
    case "merge": {
      const index = args.indexOf("--sha");
      const sha = index < 0 ? undefined : args[index + 1];
      if (!sha) throw new Error("GitLab request refused");
      return send(`${path}/merge`, { sha, ...(args.includes("--squash") ? { squash: true } : {}), auto_merge: args.includes("--auto-merge=true") });
    }
    case "rebase": {
      await send(`${path}/rebase`, {});
      const deadline = Date.now() + 30_000;
      while (Date.now() < deadline) {
        const raw: unknown = JSON.parse(await gitLabDirectRequest(origin, `${path}?include_rebase_in_progress=true`, "GET", undefined, token, signal, fetcher));
        if (!raw || typeof raw !== "object" || typeof (raw as { rebase_in_progress?: unknown }).rebase_in_progress !== "boolean") throw new Error("GitLab rebase state unavailable");
        if (!(raw as { rebase_in_progress: boolean }).rebase_in_progress) {
          if ((raw as { merge_error?: unknown }).merge_error != null) throw new Error("GitLab rebase failed");
          return "{}";
        }
        await delay(250, undefined, { signal });
      }
      throw new Error("GitLab rebase outcome unknown");
    }
    case "close": return send(path, { state_event: "close" });
    case "reopen": return send(path, { state_event: "reopen" });
    case "update": {
      if (!args.includes("--ready") && !args.includes("--draft")) throw new Error("GitLab request refused");
      const raw: unknown = JSON.parse(await gitLabDirectRequest(origin, path, "GET", undefined, token, signal, fetcher));
      if (!raw || typeof raw !== "object" || (raw as { iid?: unknown }).iid !== key.number || typeof (raw as { title?: unknown }).title !== "string") throw new Error("GitLab request refused");
      const title = (raw as { title: string }).title;
      const prefix = /^(?:\[draft\]|\(draft\)|draft:)\s*/iu;
      const updated = args.includes("--ready") ? title.replace(prefix, "") : prefix.test(title) ? title : `Draft: ${title}`;
      if (!updated.trim()) throw new Error("GitLab request refused");
      return send(path, { title: updated });
    }
    default: throw new Error("GitLab request refused");
  }
}

export async function gitLabDirectRequest(origin: string, path: string, method: "GET" | "POST" | "PUT" | "DELETE", body: string | undefined, token: string, signal: AbortSignal, fetcher: typeof fetch = fetch): Promise<string> {
  const base = new URL(origin);
  if (base.origin !== origin || base.protocol !== "https:" || base.username || base.password || path.startsWith("/") || path.includes("://")) throw new Error("GitLab request refused");
  const target = new URL(path === "graphql" ? "/api/graphql" : `/api/v4/${path}`, base);
  if (target.origin !== base.origin || !token) throw new Error("GitLab request refused");
  const response = await fetcher(target, { method, redirect: "manual", signal,
    headers: { Authorization: `Bearer ${token}`, ...(body === undefined ? {} : { "Content-Type": "application/json" }) },
    ...(body === undefined ? {} : { body }) });
  if (!response.ok) { await response.body?.cancel(); throw new Error("GitLab request failed"); }
  return readBoundedResponse(response);
}

export async function readBoundedResponse(response: Response): Promise<string> {
  if (!response.body) return "";
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    for (;;) {
      const next = await reader.read();
      if (next.done) break;
      size += next.value.byteLength;
      if (size > MAX_RESPONSE_BYTES) throw new Error("GitLab response too large");
      chunks.push(next.value);
    }
  } catch (error) { await reader.cancel().catch(() => {}); throw error; }
  const bytes = new Uint8Array(size);
  let offset = 0;
  for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.byteLength; }
  return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
}
