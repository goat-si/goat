// Adapted from v1 BitbucketPullRequestApi.ts:713-871; redirects are never followed for writes.
import { ForgeError, type PullRequestKey } from "../protocol.ts";
import type { WriteMethod } from "../pr-writes.ts";
import { readBoundedResponse } from "./gitlab-direct.ts";

type Credential = { origin: string; value: string; field?: "accessToken" | "apiToken"; account?: string | null };
export async function bitbucketDirectWrite(method: WriteMethod, key: PullRequestKey, input: Record<string, unknown>, credential: Credential, signal: AbortSignal): Promise<object> {
  const base = new URL(credential.origin);
  if (base.origin !== credential.origin || !["http:", "https:"].includes(base.protocol) || base.username || base.password) throw new ForgeError("unavailable");
  const parts = key.repository.split("/");
  if (parts.length !== 2 || parts.some((part) => !part || part === "." || part === "..")) throw new ForgeError("bad_request");
  if (!credential.value || (credential.field === "apiToken" && !credential.account?.trim())) throw new ForgeError("unavailable");
  const pr = `/2.0/repositories/${parts.map(encodeURIComponent).join("/")}/pullrequests/${key.number}`;
  const authorization = credential.field === "apiToken"
    ? `Basic ${Buffer.from(`${credential.account ?? ""}:${credential.value}`).toString("base64")}`
    : `Bearer ${credential.value}`;
  const send = async (verb: "GET" | "POST" | "PUT" | "DELETE", path: string, body?: object) => {
    const url = new URL(path, base);
    if (url.origin !== base.origin || !url.pathname.startsWith(pr)) throw new ForgeError("bad_request");
    const response = await fetch(url, { method: verb, redirect: "manual", signal, headers: { Authorization: authorization, ...(body === undefined ? {} : { "Content-Type": "application/json" }) }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
    if (!response.ok) { await response.body?.cancel(); throw new ForgeError("transport"); }
    return readBoundedResponse(response);
  };
  const comment = (body: unknown) => ({ content: { raw: body } });
  switch (method) {
    case "pr.run_action": {
      if (input.action === "merge") {
        const strategy = input.mergeMethod === "squash" ? "squash" : input.mergeMethod === "rebase" ? "rebase_fast_forward" : "merge_commit";
        await send("POST", `${pr}/merge`, { merge_strategy: strategy });
      } else if (input.action === "close") await send("POST", `${pr}/decline`);
      else throw new ForgeError("unavailable");
      break;
    }
    case "pr.update": await send("PUT", pr, { ...(input.title === undefined ? {} : { title: input.title }), ...(input.body === undefined ? {} : { description: input.body }) }); break;
    case "pr.comment": await send("POST", `${pr}/comments`, comment(input.body)); break;
    case "pr.update_comment": await send("PUT", `${pr}/comments/${encodeURIComponent(String(input.commentId))}`, comment(input.body)); break;
    case "pr.reply_thread": {
      const id = Number(input.threadId);
      if (!Number.isSafeInteger(id) || id <= 0) throw new ForgeError("bad_request");
      await send("POST", `${pr}/comments`, { ...comment(input.body), parent: { id } }); break;
    }
    case "pr.set_thread_resolution": await send(input.resolved ? "POST" : "DELETE", `${pr}/comments/${encodeURIComponent(String(input.threadId))}/resolve`); break;
    case "pr.request_reviewers": {
      const raw: unknown = JSON.parse(await send("GET", pr));
      if (!raw || typeof raw !== "object" || !Array.isArray((raw as { reviewers?: unknown }).reviewers)) throw new ForgeError("transport");
      const ids = new Set((raw as { reviewers: Array<{ uuid?: unknown }> }).reviewers.map((r) => r.uuid).filter((id): id is string => typeof id === "string" && id.length > 0));
      for (const reviewer of input.reviewers as Array<{ id: string }>) input.requested ? ids.add(reviewer.id) : ids.delete(reviewer.id);
      await send("PUT", pr, { reviewers: [...ids].map((uuid) => ({ uuid })) }); break;
    }
    case "pr.submit_review": {
      for (const item of input.comments as Array<{ body: string; path: string; position: { kind: string; newLine?: number; oldLine?: number; side?: string } }>) {
        const p = item.position;
        const line = p.kind === "deleted" || (p.kind === "context" && p.side === "left") ? { from: p.oldLine } : { to: p.newLine };
        await send("POST", `${pr}/comments`, { ...comment(item.body), inline: { path: item.path, ...line } });
      }
      if (typeof input.body === "string" && input.body.trim()) await send("POST", `${pr}/comments`, comment(input.body));
      if (input.verdict === "approve") await send("POST", `${pr}/approve`);
      else if (input.verdict === "request-changes") await send("POST", `${pr}/request-changes`);
      break;
    }
    default: throw new ForgeError("unavailable");
  }
  return {};
}
