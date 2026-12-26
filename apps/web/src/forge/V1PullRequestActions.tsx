// Adapted from GOAT 1 PullRequestDetailActions.tsx / PullRequestActionsMenu.tsx @ 916b5ccc1b2.
import { useRef, useState } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index";
import type { PullRequestAction, PullRequestActionWireInput, PullRequestDetail, PullRequestMergeMethod, PullRequestUpdateMethod } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { ChevronDownIcon } from "../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { MenuCheckboxItem, MenuItem, MenuSeparator } from "../components/ui/menu";
import { AlertDialog, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogPopup, AlertDialogTitle } from "../components/ui/alert-dialog";
import type { ForgePort } from "./forgePort";
import type { PrActionScope } from "./forgePrActionsPort";
import type { usePrActions } from "./usePrActions";
import { deriveChecksState, mergeRequiredContexts } from "./pullRequestPresentation";
import { pullRequestIsHeld } from "./pullRequestHold";
import { unlessChanged, type KeepText } from "../ui-state/keptText";

type State = ReturnType<typeof usePrActions>;
export function PrChangeBase({ detail, state, port, canWrite, github, scope, onRefresh }: { detail: PullRequestDetail; state: State; port: ForgePort; canWrite: boolean; github: boolean; scope: PrActionScope | null; onRefresh: () => void }) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [candidates, setCandidates] = useState<string[] | undefined>();
  const [loading, setLoading] = useState(false);
  const generation = useRef(0);
  if (!github || detail.summary.state !== "open" || !canWrite || !actionPolicy(detail, state, port).edit || !state.permissions?.viewerPermissions.actions.includes("approve-workflows")) return null;
  const choices = candidates?.filter((branch) => branch !== detail.summary.baseBranch && branch.toLocaleLowerCase().includes(query.toLocaleLowerCase())) ?? [];
  return <><Button size="xs" variant="outline" disabled={state.pending || !!state.uncertain || !scope || !port.getPrBaseCandidates || !port.supportsPrMethod?.("pull_request_base_candidates")} onClick={() => { if (!scope || !port.getPrBaseCandidates) return; const id = ++generation.current; setOpen(true); setCandidates(undefined); setLoading(true); void port.getPrBaseCandidates({ ...scope, input: {} }).then((items) => { if (generation.current === id) setCandidates(items); }).catch(() => {}).finally(() => { if (generation.current === id) setLoading(false); }); }}>{t("pullRequestPanel.changeBase")}</Button><AlertDialog open={open} onOpenChange={(value) => { setOpen(value); if (!value) { generation.current++; setLoading(false); setQuery(""); setSelected(null); } }}><AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{t("pullRequestPanel.changeBase")}</AlertDialogTitle><AlertDialogDescription>{selected ? t("pullRequestPanel.changeBaseWarning", { branch: selected }) : t("pullRequestPanel.chooseBase")}</AlertDialogDescription></AlertDialogHeader>{selected === null ? <div className="space-y-2"><input aria-label={t("pullRequestPanel.searchBranches")} value={query} onChange={(event) => setQuery(event.target.value)} className="w-full rounded-sm border border-border bg-background px-2 py-1 text-xs" />{loading ? <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.working")}</p> : candidates === undefined ? <p role="alert" className="text-xs text-destructive">{t("pullRequestPanel.baseBranchesUnavailable")}</p> : <div className="max-h-48 overflow-auto">{choices.map((branch) => <Button key={branch} size="xs" variant="ghost" className="w-full justify-start" onClick={() => setSelected(branch)}>{branch}</Button>)}{choices.length === 0 ? <p className="text-xs text-muted-foreground">{t("pullRequestPanel.noBaseBranches")}</p> : null}{candidates.length === 100 ? <p className="text-xs text-muted-foreground">{t("pullRequestPanel.baseBranchesLimited")}</p> : null}</div>}</div> : null}{state.uncertain ? <p role="alert" className="text-xs text-warning-foreground">{state.uncertain}</p> : state.message ? <p role="alert" className="text-xs text-destructive">{state.message}</p> : null}<AlertDialogFooter><Button variant="outline" disabled={state.pending} onClick={() => selected ? setSelected(null) : setOpen(false)}>{t("settings.archived.cancel")}</Button>{selected ? <Button disabled={state.pending || !!state.uncertain} onClick={() => { void state.perform("update", { baseRefName: selected }).then((ok) => { if (ok) { setOpen(false); setSelected(null); onRefresh(); } }); }}>{t("pullRequestPanel.confirmBase")}</Button> : null}</AlertDialogFooter></AlertDialogPopup></AlertDialog></>;
}
const MERGE_METHODS: PullRequestMergeMethod[] = ["merge", "squash", "rebase", "fast-forward"];
const MERGE_LABEL: Record<PullRequestMergeMethod, WebTranslationKey> = { merge: "pullRequestPanel.methodMerge", squash: "pullRequestPanel.methodSquash", rebase: "pullRequestPanel.methodRebase", "fast-forward": "pullRequestPanel.methodFastForward" };
export function actionPolicy(detail: PullRequestDetail, state: State, port: ForgePort) {
  const capabilities = state.permissions?.capabilities, viewer = state.permissions?.viewerPermissions;
  const action = (name: PullRequestAction) => state.ownerUnavailable !== "action" && port.supportsPrMethod?.("pull_request_run_action") === true && capabilities?.actions.includes(name) === true && viewer?.actions.includes(name) === true;
  const edit = state.ownerUnavailable !== "update" && port.supportsPrMethod?.("pull_request_update") === true && capabilities?.edit?.changeRequest === true && viewer?.editChangeRequest === true;
  const methods = MERGE_METHODS.filter((method) => capabilities?.mergeMethods.includes(method) && detail.mergeCapabilities?.[method] === true);
  const updates: PullRequestUpdateMethod[] = (["merge", "rebase"] as const).filter((method) => capabilities?.updateMethods?.includes(method) && viewer?.updateMethods?.includes(method));
  const checksKnown = detail.summary.checksState === "passing" && detail.checks !== undefined && mergeRequiredContexts(detail.checks, detail.requiredContexts, detail.requiredPolicy).every((check) => ["success", "skipped", "neutral"].includes(check.status));
  const policyKnown = detail.requiredPolicy === undefined ? detail.summary.host.toLowerCase() !== "github.com" : detail.requiredPolicy.state === "complete";
  // GitHub IMMEDIATELY_MERGEABLE (vendored v1 gitHubPullRequestJson.ts:1434): BEHIND, BLOCKED, DIRTY and DRAFT wait.
  const mergeStateReady = detail.mergeStateStatus === undefined || ["CLEAN", "HAS_HOOKS", "UNSTABLE"].includes(detail.mergeStateStatus.toUpperCase());
  return { action, edit, methods, updates, mergeReady: detail.summary.state === "open" && !detail.summary.isDraft && detail.summary.mergeability === "mergeable" && mergeStateReady && checksKnown && policyKnown && !!detail.headSha && methods.length > 0 };
}
function primaryAutoMerge(detail: PullRequestDetail, state: State, port: ForgePort): boolean {
  const policy = actionPolicy(detail, state, port);
  const combined = mergeRequiredContexts(detail.checks ?? [], detail.requiredContexts, detail.requiredPolicy);
  const checks = (combined.length ? deriveChecksState(combined) : null) ?? detail.summary.checksState;
  const effectiveChecks = checks !== "failing" && detail.checks?.some((check) => check.status === "action-required") ? "pending" : checks;
  // GOAT 1 pullRequestDetail.logic.ts:107-113: known non-passing checks promote auto-merge.
  return detail.summary.state === "open" && !detail.summary.isDraft && detail.summary.mergeability !== "conflicting" && state.permissions?.autoMergeEnabled === false && (effectiveChecks === "pending" || effectiveChecks === "failing") && policy.methods.length > 0 && policy.action("enable-auto-merge");
}
function autoMergeInput(detail: PullRequestDetail, state: State, method: PullRequestMergeMethod): PullRequestActionWireInput {
  return { action: "enable-auto-merge", mergeMethod: method, ...(detail.headSha && state.permissions?.capabilities.expectedHeadMergeMethods?.includes(method) ? { headSha: detail.headSha } : {}) };
}
export function PrMergeBox({ detail, state, port, selected, setSelected, github = false }: { detail: PullRequestDetail; state: State; port: ForgePort; selected: PullRequestMergeMethod; setSelected: (method: PullRequestMergeMethod) => void; github?: boolean }) {
  const t = useWebT();
  const policy = actionPolicy(detail, state, port);
  const mergeReady = policy.mergeReady && (!(github || detail.requiredPolicy !== undefined) || detail.requiredPolicy?.state === "complete");
  const [armed, setArmed] = useState<"merge" | "enable-auto-merge" | null>(null);
  const method = policy.methods.includes(selected) ? selected : policy.methods[0];
  if (detail.summary.state !== "open") return null;
  if (detail.summary.isDraft && policy.action("ready")) return <Button size="xs" disabled={state.pending} onClick={() => void state.perform("action", { action: "ready" })}>{t("pullRequestPanel.ready")}</Button>;
  const canEnableAuto = state.permissions?.autoMergeEnabled === false && policy.action("enable-auto-merge") && policy.methods.length > 0;
  if (!policy.action("merge") && !canEnableAuto) return null;
  const autoPrimary = primaryAutoMerge(detail, state, port);
  const reason = t("pullRequestPanel.mergeUnavailable");
  return <div className="flex min-w-0 items-center gap-1" data-pr-merge-box=""><label className="relative inline-flex items-center text-xs"><span className="sr-only">{t("pullRequestPanel.mergeMethod")}</span><select aria-label={t("pullRequestPanel.mergeMethod")} className="h-6 max-w-36 cursor-pointer appearance-none rounded-md border border-input bg-background bg-none pl-2 pr-6 text-xs font-medium text-foreground outline-none transition-colors hover:border-border focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-60" style={{ backgroundImage: "none" }} disabled={state.pending || policy.methods.length === 0} value={method ?? ""} onChange={(event) => { setSelected(event.target.value as PullRequestMergeMethod); setArmed(null); }}>{policy.methods.map((entry) => <option key={entry} value={entry}>{t(MERGE_LABEL[entry])}</option>)}</select><ChevronDownIcon aria-hidden className="pointer-events-none absolute right-1.5 size-3 text-muted-foreground" /></label>{autoPrimary && method ? <Button size="xs" aria-label={armed === "enable-auto-merge" ? t("pullRequestPanel.confirmAuto") : t("pullRequestPanel.autoWithMethod", { method: t(MERGE_LABEL[method]).toLocaleLowerCase() })} disabled={state.pending} onClick={() => { if (armed !== "enable-auto-merge") { setArmed("enable-auto-merge"); return; } setArmed(null); void state.perform("action", autoMergeInput(detail, state, method)); }}>{state.pending ? t("pullRequestPanel.enabling") : armed === "enable-auto-merge" ? t("pullRequestPanel.confirmAuto") : t("pullRequestPanel.autoWithMethod", { method: t(MERGE_LABEL[method]).toLocaleLowerCase() })}</Button> : policy.action("merge") ? <Tooltip><TooltipTrigger render={<span data-testid="pr-merge-tooltip" className="inline-flex shrink-0" />}><Button size="xs" aria-label={armed === "merge" ? t("pullRequestPanel.confirmMerge") : t("pullRequestPanel.mergePr")} aria-description={!mergeReady ? reason : undefined} disabled={state.pending || !mergeReady || !method} onClick={() => { if (armed !== "merge") { setArmed("merge"); return; } setArmed(null); if (method && detail.headSha) void state.perform("action", { action: "merge", mergeMethod: method, headSha: detail.headSha }); }}>{state.pending ? t("pullRequestPanel.working") : armed === "merge" ? t("pullRequestPanel.confirmMerge") : t("pullRequestPanel.mergePr")}</Button></TooltipTrigger><TooltipPopup side="top">{mergeReady ? t("pullRequestPanel.mergePr") : reason}</TooltipPopup></Tooltip> : null}</div>;
}
export function PrAutoMergeStatus({ detail, state, port }: { detail: PullRequestDetail; state: State; port: ForgePort }) {
  const t = useWebT();
  if (detail.summary.state !== "open" || state.permissions?.autoMergeEnabled !== true || !actionPolicy(detail, state, port).action("disable-auto-merge")) return null;
  const method = state.permissions.autoMergeMethod;
  return <span className="text-xs text-muted-foreground">{method ? t("pullRequestPanel.autoWithMethod", { method: t(MERGE_LABEL[method]).toLocaleLowerCase() }) : t("pullRequestPanel.autoMerge")}</span>;
}
/** Re-run the failed jobs of failed checks on the head shown; two clicks, like approving workflows. */
export function PrRerunFailedChecks({ detail, state, port }: { detail: PullRequestDetail; state: State; port: ForgePort }) {
  const t = useWebT();
  const [armed, setArmed] = useState(false);
  const failed = detail.checks?.some((check) => check.status === "failure" || check.status === "cancelled") === true;
  const headSha = detail.headSha;
  if (detail.summary.state !== "open" || !failed || !headSha || !actionPolicy(detail, state, port).action("rerun-failed-checks")) return null;
  return <div className="flex items-center justify-end text-xs"><Button size="xs" variant="outline" data-pr-rerun-failed-checks="" disabled={state.pending} onClick={() => { if (!armed) { setArmed(true); return; } setArmed(false); void state.perform("action", { action: "rerun-failed-checks", headSha }); }}>{armed ? t("pullRequestPanel.confirmRerun") : t("pullRequestPanel.rerunFailedChecks")}</Button></div>;
}
// Mirrors the helper's repository-bound Actions URL admission for the checks currently shown.
function isActionsCheck(url: string | null | undefined, host: string, repository: string): boolean {
  if (!url) return false;
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== "https:" || parsed.host.toLowerCase() !== host.toLowerCase() || parsed.username || parsed.password) return false;
    const match = /^\/([^/]+)\/([^/]+)\/actions\/runs\/([1-9][0-9]{0,15})(?:\/job\/[1-9][0-9]{0,15})?\/?$/u.exec(parsed.pathname);
    return !!match && `${match[1]}/${match[2]}`.toLowerCase() === repository.toLowerCase() && Number.isSafeInteger(Number(match[3]));
  } catch { return false; }
}
export function PrRerunAllChecks({ detail, state, port }: { detail: PullRequestDetail; state: State; port: ForgePort }) {
  const t = useWebT();
  const [armed, setArmed] = useState(false);
  const headSha = detail.headSha;
  if (detail.summary.state !== "open" || !detail.checks?.length || !headSha || !actionPolicy(detail, state, port).action("rerun-all-checks")) return null;
  const omitted = detail.checks.filter((check) => !isActionsCheck(check.url, detail.summary.host, detail.summary.repository)).length;
  return <div className="flex flex-wrap items-center justify-end gap-2 text-xs">{omitted ? <span className="text-muted-foreground">{t("pullRequestPanel.rerunAllOmitted", { count: omitted })}</span> : null}<Button size="xs" variant="outline" disabled={state.pending || omitted === detail.checks.length} onClick={() => { if (!armed) { setArmed(true); return; } setArmed(false); void state.perform("action", { action: "rerun-all-checks", headSha }); }}>{armed ? t("pullRequestPanel.confirmRerunAll") : t("pullRequestPanel.rerunAllChecks")}</Button></div>;
}
export function PrMergeQueue({ detail, state, port, onRefresh }: { detail: PullRequestDetail; state: State; port: ForgePort; onRefresh: () => void }) {
  const t = useWebT();
  const [armed, setArmed] = useState(false);
  const queue = detail.mergeQueue;
  const headSha = detail.headSha;
  if (detail.summary.state !== "open" || !queue?.enabled || !headSha) return null;
  const queued = queue.entryState !== null;
  const action = queued ? "dequeue-merge-queue" : "enqueue-merge-queue";
  if ((!queued && (queue.autoMergeAllowed || pullRequestIsHeld(detail))) || !actionPolicy(detail, state, port).action(action)) return null;
  return <div className="flex flex-col items-start gap-1">{queued && armed ? <span className="text-xs text-muted-foreground">{t("pullRequestPanel.dequeueHeadRace")}</span> : null}<Button size="xs" variant="outline" disabled={state.pending} onClick={() => { if (!armed) { setArmed(true); return; } setArmed(false); void state.perform("action", { action, headSha }).then((ok) => { if (ok) onRefresh(); }); }}>{queued ? t(armed ? "pullRequestPanel.confirmDequeue" : "pullRequestPanel.dequeue") : t(armed ? "pullRequestPanel.confirmEnqueue" : "pullRequestPanel.enqueue")}</Button></div>;
}
export function PrApproveWorkflows({ detail, state, port }: { detail: PullRequestDetail; state: State; port: ForgePort }) {
  const t = useWebT();
  const [armed, setArmed] = useState(false);
  const count = state.permissions?.workflowApprovalsRequired;
  if (detail.summary.state !== "open" || count === undefined || count <= 0 || !actionPolicy(detail, state, port).action("approve-workflows")) return null;
  return <div className="flex items-center justify-between gap-2 text-xs"><span>{t(count === 1 ? "pullRequestPanel.workflowOne" : "pullRequestPanel.workflowOther", { count })}</span><Button size="xs" variant="outline" disabled={state.pending} onClick={() => { if (!armed) { setArmed(true); return; } setArmed(false); void state.perform("action", { action: "approve-workflows" }); }}>{armed ? t("pullRequestPanel.confirmApprove") : t("pullRequestPanel.approveWorkflows")}</Button></div>;
}
export function PrActionMenu({ detail, state, port, onDelete, selected, canWrite, onRefresh }: { detail: PullRequestDetail; state: State; port: ForgePort; onDelete: () => void; selected: PullRequestMergeMethod; canWrite: boolean; onRefresh: () => void }) {
  const t = useWebT();
  const policy = actionPolicy(detail, state, port);
  const [armed, setArmed] = useState<PullRequestAction | null>(null);
  const item = (label: string, input: PullRequestActionWireInput, confirm = false) => <MenuItem key={`${input.action}:${input.updateMethod ?? ""}`} disabled={state.pending} closeOnClick={!confirm || armed === input.action} onClick={() => { if (confirm && armed !== input.action) { setArmed(input.action); return; } setArmed(null); void state.perform("action", input); }}>{armed === input.action && confirm ? input.action === "enable-auto-merge" ? t("pullRequestPanel.confirmAuto") : input.action === "close" ? t("pullRequestPanel.confirmClose") : input.action === "revert" ? t("pullRequestPanel.confirmRevert") : t("pullRequestPanel.confirmAction", { action: label }) : label}</MenuItem>;
  const open = detail.summary.state === "open", closed = detail.summary.state === "closed", merged = detail.summary.state === "merged";
  const method = policy.methods.includes(selected) ? selected : policy.methods[0];
  const auto = state.permissions?.autoMergeEnabled;
  return <><MenuSeparator />{detail.canEditMaintainerEdits === true && detail.maintainerCanModify !== undefined ? <><MenuCheckboxItem variant="icon" checked={detail.maintainerCanModify} disabled={!canWrite || !policy.edit || state.permissions?.capabilities.edit?.maintainerEdits !== true || state.permissions?.viewerPermissions.maintainerEdits !== true || state.pending || !!state.uncertain} closeOnClick={false} onCheckedChange={(value) => { void state.perform("update", { maintainerCanModify: value }).then((ok) => { if (ok) onRefresh(); }); }}><span className="flex max-w-xs flex-col gap-0.5"><span>{t("pullRequestPanel.maintainerEdits")}</span><span className="text-xs text-muted-foreground">{t("pullRequestPanel.maintainerEditsHint")}</span></span></MenuCheckboxItem><MenuSeparator /></> : null}{open && auto === true && policy.action("disable-auto-merge") ? item(t("pullRequestPanel.disableAuto"), { action: "disable-auto-merge" }) : open && auto === false && !primaryAutoMerge(detail, state, port) && !detail.summary.isDraft && detail.summary.mergeability !== "conflicting" && method && policy.action("enable-auto-merge") ? item(t("pullRequestPanel.enableAuto"), autoMergeInput(detail, state, method), true) : null}{open && !detail.summary.isDraft && policy.action("draft") ? item(t("pullRequestPanel.convertDraft"), { action: "draft" }) : null}{open && policy.action("update-branch") ? policy.updates.map((method) => item(t("pullRequestPanel.updateBranch", { method: t(method === "merge" ? "pullRequestPanel.methodMerge" : "pullRequestPanel.methodRebaseShort").toLocaleLowerCase() }), { action: "update-branch", updateMethod: method })) : null}{open && policy.action("close") ? item(t("pullRequestPanel.closePr"), { action: "close" }, true) : null}{closed && policy.action("reopen") ? item(t("pullRequestPanel.reopenPr"), { action: "reopen" }) : null}{merged && policy.action("revert") ? item(t("pullRequestPanel.revertChanges"), { action: "revert" }, true) : null}{(closed || merged) && state.permissions?.capabilities.deleteBranch === true && policy.action("delete-branch") ? <MenuItem disabled={state.pending} onClick={onDelete}>{t("branchDelete.deleteBranch")}</MenuItem> : null}</>;
}
export function PrDeleteConfirmation({ open, setOpen, detail, state, port }: { open: boolean; setOpen: (value: boolean) => void; detail: PullRequestDetail; state: State; port: ForgePort }) {
  const t = useWebT();
  return <AlertDialog open={open} onOpenChange={setOpen}><AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{t("pullRequestPanel.deleteQuestion", { branch: detail.summary.headBranch })}</AlertDialogTitle><AlertDialogDescription>{t("pullRequestPanel.deleteExplanation")}</AlertDialogDescription></AlertDialogHeader><AlertDialogFooter><Button variant="outline" disabled={state.pending} onClick={() => setOpen(false)}>{t("settings.archived.cancel")}</Button><Button variant="destructive" disabled={state.pending || !actionPolicy(detail, state, port).action("delete-branch") || state.permissions?.capabilities.deleteBranch !== true} onClick={() => { void state.perform("action", { action: "delete-branch" }).then((ok) => { if (ok) setOpen(false); }); }}>{t("branchDelete.deleteBranch")}</Button></AlertDialogFooter></AlertDialogPopup></AlertDialog>;
}
/** The description being written, and the one it started from. */
export type PrDescriptionDraft = { readonly text: string; readonly base: string };
export function PrDescriptionEditor({ body, canEdit, state, draft: kept, setDraft }: { body: string | undefined; canEdit: boolean; state: State; draft: PrDescriptionDraft | undefined; setDraft: KeepText<PrDescriptionDraft> }) {
  const t = useWebT();
  // Already the description (a save that ended while another pull request was open): nothing is left to write.
  const draft = kept && kept.text === body && kept.base !== body ? undefined : kept;
  if (!draft && (!canEdit || body === undefined)) return null;
  if (!draft) return <Button size="xs" variant="ghost" aria-label={t("pullRequestPanel.editDescription")} disabled={state.pending} onClick={() => setDraft({ text: body ?? "", base: body ?? "" })}>{t("common.memoryFileEdit")}</Button>;
  const changed = !state.pending && body !== undefined && draft.base !== body;
  return <div className="space-y-2"><textarea aria-label={t("forge.prDescription")} className="min-h-32 w-full rounded-sm border border-border bg-background p-2 text-xs" value={draft.text} disabled={state.pending} onChange={(event) => setDraft({ ...draft, text: event.target.value })} />{changed ? <p role="status" className="text-xs text-muted-foreground">{t("common.keptTextChanged")}</p> : null}<div className="flex justify-end gap-2"><Button size="xs" variant="ghost" disabled={state.pending} onClick={() => setDraft(undefined)}>{t(changed ? "common.keptTextUseNew" : "settings.archived.cancel")}</Button><Button size="xs" variant="outline" aria-label={changed ? undefined : t("pullRequestPanel.saveDescription")} disabled={state.pending || !canEdit} onClick={() => { if (draft.text === body) setDraft(undefined); else void state.perform("update", { body: draft.text }).then((ok) => { if (ok) setDraft(unlessChanged(draft)); }); }}>{state.pending ? t("pullRequestPanel.working") : t(changed ? "common.keptTextReplace" : "common.memoryEditorSave")}</Button></div></div>;
}
