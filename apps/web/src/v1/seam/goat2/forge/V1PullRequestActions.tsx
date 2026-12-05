// Adapted from GOAT 1 PullRequestDetailActions.tsx / PullRequestActionsMenu.tsx @ 916b5ccc1b2.
import { useState } from "react";
import type { PullRequestAction, PullRequestActionWireInput, PullRequestDetail, PullRequestMergeMethod, PullRequestUpdateMethod } from "@goat2/contracts-rs";
import { Button } from "../../../components/ui/button";
import { MenuItem, MenuSeparator } from "../../../components/ui/menu";
import { AlertDialog, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogPopup, AlertDialogTitle } from "../../../components/ui/alert-dialog";
import type { ForgePort } from "./forgePort";
import type { usePrActions } from "./usePrActions";

type State = ReturnType<typeof usePrActions>;
const MERGE_METHODS: PullRequestMergeMethod[] = ["merge", "squash", "rebase", "fast-forward"];
const MERGE_LABEL: Record<PullRequestMergeMethod, string> = { merge: "Merge", squash: "Squash and merge", rebase: "Rebase and merge", "fast-forward": "Fast-forward merge" };
export function actionPolicy(detail: PullRequestDetail, state: State, port: ForgePort) {
  const capabilities = state.permissions?.capabilities, viewer = state.permissions?.viewerPermissions;
  const action = (name: PullRequestAction) => state.ownerUnavailable !== "action" && port.supportsPrMethod?.("pull_request_run_action") === true && capabilities?.actions.includes(name) === true && viewer?.actions.includes(name) === true;
  const edit = state.ownerUnavailable !== "update" && port.supportsPrMethod?.("pull_request_update") === true && capabilities?.edit?.changeRequest === true && viewer?.editChangeRequest === true;
  const methods = MERGE_METHODS.filter((method) => capabilities?.mergeMethods.includes(method) && detail.mergeCapabilities?.[method] === true);
  const updates: PullRequestUpdateMethod[] = (["merge", "rebase"] as const).filter((method) => capabilities?.updateMethods?.includes(method) && viewer?.updateMethods?.includes(method));
  const checksKnown = detail.summary.checksState === "passing" && detail.checks !== undefined && detail.checks.every((check) => ["success", "skipped", "neutral"].includes(check.status));
  return { action, edit, methods, updates, mergeReady: detail.summary.state === "open" && !detail.summary.isDraft && detail.summary.mergeability === "mergeable" && checksKnown && !!detail.headSha && methods.length > 0 };
}
export function PrMergeBox({ detail, state, port, selected, setSelected }: { detail: PullRequestDetail; state: State; port: ForgePort; selected: PullRequestMergeMethod; setSelected: (method: PullRequestMergeMethod) => void }) {
  const policy = actionPolicy(detail, state, port);
  const [armed, setArmed] = useState(false);
  const method = policy.methods.includes(selected) ? selected : policy.methods[0];
  if (detail.summary.state !== "open") return null;
  if (detail.summary.isDraft && policy.action("ready")) return <Button size="xs" disabled={state.pending} onClick={() => void state.perform("action", { action: "ready" })}>Ready for review</Button>;
  const canEnableAuto = state.permissions?.autoMergeEnabled === false && policy.action("enable-auto-merge") && policy.methods.length > 0;
  if (!policy.action("merge") && !canEnableAuto) return null;
  return <div className="flex min-w-0 items-center gap-1" data-pr-merge-box=""><label className="text-xs"><span className="sr-only">Merge method</span> <select aria-label="Merge method" className="h-6 max-w-32 rounded border bg-background px-1 text-xs" disabled={state.pending || policy.methods.length === 0} value={method ?? ""} onChange={(event) => { setSelected(event.target.value as PullRequestMergeMethod); setArmed(false); }}>{policy.methods.map((entry) => <option key={entry} value={entry}>{MERGE_LABEL[entry]}</option>)}</select></label>{policy.action("merge") ? <Button size="xs" aria-label={armed ? "Confirm merge?" : "Merge pull request"} disabled={state.pending || !policy.mergeReady || !method} onClick={() => { if (!armed) { setArmed(true); return; } setArmed(false); if (method && detail.headSha) void state.perform("action", { action: "merge", mergeMethod: method, headSha: detail.headSha }); }}>{state.pending ? "Working..." : armed ? "Confirm merge?" : "Merge pull request"}</Button> : null}{!policy.mergeReady ? <span className="sr-only">Merge unavailable until mergeability, checks, head and merge methods are known and ready.</span> : null}</div>;
}
export function PrAutoMergeStatus({ detail, state, port }: { detail: PullRequestDetail; state: State; port: ForgePort }) {
  if (detail.summary.state !== "open" || state.permissions?.autoMergeEnabled !== true || !actionPolicy(detail, state, port).action("disable-auto-merge")) return null;
  const method = state.permissions.autoMergeMethod;
  return <span className="text-xs text-muted-foreground">Auto-merge{method ? ` (${MERGE_LABEL[method].toLowerCase()})` : ""}</span>;
}
export function PrApproveWorkflows({ detail, state, port }: { detail: PullRequestDetail; state: State; port: ForgePort }) {
  const [armed, setArmed] = useState(false);
  const count = state.permissions?.workflowApprovalsRequired;
  if (detail.summary.state !== "open" || count === undefined || count <= 0 || !actionPolicy(detail, state, port).action("approve-workflows")) return null;
  return <div className="flex items-center justify-between gap-2 text-xs"><span>{count} {count === 1 ? "workflow" : "workflows"} awaiting approval</span><Button size="xs" variant="outline" disabled={state.pending} onClick={() => { if (!armed) { setArmed(true); return; } setArmed(false); void state.perform("action", { action: "approve-workflows" }); }}>{armed ? "Confirm approve?" : "Approve workflows to run"}</Button></div>;
}
export function PrActionMenu({ detail, state, port, onDelete, selected }: { detail: PullRequestDetail; state: State; port: ForgePort; onDelete: () => void; selected: PullRequestMergeMethod }) {
  const policy = actionPolicy(detail, state, port);
  const [armed, setArmed] = useState<PullRequestAction | null>(null);
  const item = (label: string, input: PullRequestActionWireInput, confirm = false) => <MenuItem key={`${input.action}:${input.updateMethod ?? ""}`} disabled={state.pending} closeOnClick={!confirm || armed === input.action} onClick={() => { if (confirm && armed !== input.action) { setArmed(input.action); return; } setArmed(null); void state.perform("action", input); }}>{armed === input.action && confirm ? input.action === "enable-auto-merge" ? "Confirm auto-merge?" : `Confirm ${input.action}?` : label}</MenuItem>;
  const open = detail.summary.state === "open", closed = detail.summary.state === "closed", merged = detail.summary.state === "merged";
  const method = policy.methods.includes(selected) ? selected : policy.methods[0];
  const auto = state.permissions?.autoMergeEnabled;
  return <><MenuSeparator />{open && auto === true && policy.action("disable-auto-merge") ? item("Disable auto-merge", { action: "disable-auto-merge" }) : open && auto === false && !detail.summary.isDraft && detail.summary.mergeability !== "conflicting" && method && policy.action("enable-auto-merge") ? item("Enable auto-merge", { action: "enable-auto-merge", mergeMethod: method, ...(detail.headSha && state.permissions?.capabilities.expectedHeadMergeMethods?.includes(method) ? { headSha: detail.headSha } : {}) }, true) : null}{open && !detail.summary.isDraft && policy.action("draft") ? item("Convert to draft", { action: "draft" }) : null}{open && policy.action("update-branch") ? policy.updates.map((method) => item(`Update branch (${method})`, { action: "update-branch", updateMethod: method })) : null}{open && policy.action("close") ? item("Close pull request", { action: "close" }, true) : null}{closed && policy.action("reopen") ? item("Reopen pull request", { action: "reopen" }) : null}{merged && policy.action("revert") ? item("Revert changes", { action: "revert" }, true) : null}{(closed || merged) && state.permissions?.capabilities.deleteBranch === true && policy.action("delete-branch") ? <MenuItem disabled={state.pending} onClick={onDelete}>Delete branch</MenuItem> : null}</>;
}
export function PrDeleteConfirmation({ open, setOpen, detail, state, port }: { open: boolean; setOpen: (value: boolean) => void; detail: PullRequestDetail; state: State; port: ForgePort }) {
  return <AlertDialog open={open} onOpenChange={setOpen}><AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>Delete branch {detail.summary.headBranch}?</AlertDialogTitle><AlertDialogDescription>This deletes the remote branch. Local branches and worktrees are not changed.</AlertDialogDescription></AlertDialogHeader><AlertDialogFooter><Button variant="outline" disabled={state.pending} onClick={() => setOpen(false)}>Cancel</Button><Button variant="destructive" disabled={state.pending || !actionPolicy(detail, state, port).action("delete-branch") || state.permissions?.capabilities.deleteBranch !== true} onClick={() => { void state.perform("action", { action: "delete-branch" }).then((ok) => { if (ok) setOpen(false); }); }}>Delete branch</Button></AlertDialogFooter></AlertDialogPopup></AlertDialog>;
}
export function PrDescriptionEditor({ body, canEdit, state, draft, setDraft }: { body: string | undefined; canEdit: boolean; state: State; draft: string | null; setDraft: (value: string | null) => void }) {
  if (draft === null && (!canEdit || body === undefined)) return null;
  if (draft === null) return <Button size="xs" variant="ghost" aria-label="Edit description" disabled={state.pending} onClick={() => setDraft(body ?? "")}>Edit</Button>;
  return <div className="space-y-2"><textarea aria-label="Pull request description" className="min-h-32 w-full rounded border border-border bg-background p-2 text-xs" value={draft} disabled={state.pending} onChange={(event) => setDraft(event.target.value)} /><div className="flex justify-end gap-2"><Button size="xs" variant="ghost" disabled={state.pending} onClick={() => setDraft(null)}>Cancel</Button><Button size="xs" variant="outline" aria-label="Save description" disabled={state.pending || !canEdit} onClick={() => { if (draft === body) setDraft(null); else void state.perform("update", { body: draft }).then((ok) => { if (ok) setDraft(null); }); }}>{state.pending ? "Working..." : "Save"}</Button></div></div>;
}
