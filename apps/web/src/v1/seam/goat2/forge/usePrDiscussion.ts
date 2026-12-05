import { useRef, useState } from "react";
import { newId } from "../../../../host/client.ts";
import type { ForgePort } from "./forgePort.ts";
import type { PrActionScope } from "./forgePrActionsPort.ts";
import type { PullRequestCommentUpdateWireInput, PullRequestReactionWireInput, PullRequestThreadReplyWireInput, PullRequestThreadResolutionWireInput } from "@goat2/contracts-rs";

export function usePrDiscussion(port: ForgePort, scope: PrActionScope, scopeKey: string) {
  const [message, setMessage] = useState<string | null>(null);
  const [uncertain, setUncertain] = useState(false);
  const [pending, setPending] = useState(false);
  const [unavailable, setUnavailable] = useState<ReadonlyArray<string>>([]);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const current = useRef(scopeKey);
  const scopeEpoch = useRef(0);
  if (current.current !== scopeKey) { current.current = scopeKey; scopeEpoch.current++; }
  const busy = useRef(false);
  const [seenScope, setSeenScope] = useState(scopeKey);
  if (seenScope !== scopeKey) { setSeenScope(scopeKey); setMessage(null); setUncertain(false); setPending(false); setUnavailable([]); setDrafts({}); busy.current = false; }

  const execute = async (method: string, run: (id: string) => Promise<void>): Promise<boolean> => {
    if (busy.current || uncertain || unavailable.includes(method)) return false;
    const epoch = scopeEpoch.current;
    const isCurrent = () => current.current === scopeKey && scopeEpoch.current === epoch;
    busy.current = true; setPending(true); setMessage(null);
    try { await run(newId()); return isCurrent(); }
    catch (error: unknown) {
      if (!isCurrent()) return false;
      const detail = typeof error === "object" && error !== null ? error as { code?: string; reason?: string } : {};
      if (detail.code === "unknown_outcome" || detail.reason === "unknown_outcome") { setUncertain(true); setMessage("This action may have applied. Check the PR before trying again."); }
      else { if (detail.reason === "owner_unavailable") setUnavailable((methods) => [...methods, method]); const message = error instanceof Error ? error.message : "Pull request action failed."; setMessage(detail.reason && detail.reason !== "owner_unavailable" ? `${message} (${detail.reason})` : message); }
      return false;
    } finally { if (isCurrent()) { busy.current = false; setPending(false); } }
  };

  const comment = async (body: string, action: "comment" | "close" | "reopen"): Promise<boolean> => {
    if (busy.current || uncertain || unavailable.includes("pull_request_comment") || !port.commentPr) return false;
    const epoch = scopeEpoch.current;
    const isCurrent = () => current.current === scopeKey && scopeEpoch.current === epoch;
    busy.current = true; setPending(true); setMessage(null);
    let posted = false;
    try {
      await port.commentPr({ ...scope, input: { body } }, newId());
      posted = true;
      if (!isCurrent() || action === "comment") return true;
      if (!port.getPrCapabilities || !port.runPrAction || !port.supportsPrMethod?.("pull_request_run_action")) throw new Error("The comment was posted, but the pull request action is unavailable.");
      const fresh = await port.getPrCapabilities(scope);
      if (!isCurrent()) return true;
      if (!fresh.capabilities.actions.includes(action) || !fresh.viewerPermissions.actions.includes(action)) throw new Error("The comment was posted, but permission for the pull request action changed.");
      await port.runPrAction({ ...scope, input: { action } }, newId());
      return true;
    } catch (error: unknown) {
      if (!isCurrent()) return posted;
      const detail = typeof error === "object" && error !== null ? error as { code?: string; reason?: string } : {};
      const unknown = detail.code === "unknown_outcome" || detail.reason === "unknown_outcome";
      if (unknown) { setUncertain(true); setMessage("This action may have applied. Check the PR before trying again."); }
      else { if (detail.reason === "owner_unavailable") setUnavailable((methods) => [...methods, posted ? "pull_request_run_action" : "pull_request_comment"]); const message = error instanceof Error ? error.message : "Could not post the comment."; setMessage(detail.reason && detail.reason !== "owner_unavailable" ? `${message} (${detail.reason})` : message); }
      return posted;
    } finally { if (isCurrent()) { busy.current = false; setPending(false); } }
  };
  return {
    comment, pending, uncertain, message, unavailable,
    draft: (key: string, fallback: string) => drafts[key] ?? fallback,
    setDraft: (key: string, value: string | null) => setDrafts((old) => { const next = { ...old }; if (value === null) delete next[key]; else next[key] = value; return next; }),
    edit: (input: PullRequestCommentUpdateWireInput) => { const run = port.updatePrComment; return run ? execute("pull_request_update_comment", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
    react: (input: PullRequestReactionWireInput) => { const run = port.setPrReaction; return run ? execute("pull_request_set_reaction", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
    reply: (input: PullRequestThreadReplyWireInput) => { const run = port.replyPrThread; return run ? execute("pull_request_reply_thread", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
    resolve: (input: PullRequestThreadResolutionWireInput) => { const run = port.setPrThreadResolution; return run ? execute("pull_request_set_thread_resolution", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
  };
}
