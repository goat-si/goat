import { useRef, useState, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { beginIssueCreate, finishIssueCreate, issueCreateState, issueRepositoryName, subscribeIssueCreates } from "./issueCreateGuard.ts";
import { useIssueOptions, type IssueCandidates } from "./useIssueOptions.ts";
import { useWebT } from "../i18n/index.ts";
import { keptPlace, unlessChanged, useKeptText } from "../ui-state/keptText.ts";
import { Button } from "../components/ui/button";
import { PlusIcon } from "../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { Dialog, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { AlertDialog, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogPopup, AlertDialogTitle } from "../components/ui/alert-dialog";

export type IssueTarget = { cwd: string; host: string; repository: string; number: number; threadId?: string | undefined; machine?: MachineRef | undefined; expectedAccountId?: string | undefined };
export type IssueInput =
  | { kind: "capabilities" }
  | { kind: "candidates"; query?: string }
  | { kind: "create"; title: string; body: string; labels?: string[]; assignees?: string[] }
  | { kind: "comment"; body: string }
  | { kind: "update"; title?: string; body?: string; labels?: string[]; assignees?: string[] }
  | { kind: "state"; state: "open" | "closed"; stateReason?: "completed" | "not_planned" | "reopened" };
export type IssueResult =
  | { kind: "capabilities"; accountId: string; create: boolean; comment: boolean; update: boolean; close: boolean; reopen: boolean; metadata: boolean }
  | { kind: "candidates"; labels: string[]; assignees: string[]; truncated: boolean }
  | { kind: "created"; number: number; url: string }
  | { kind: "applied" };
export type IssueExecute = (target: IssueTarget, input: IssueInput) => Promise<IssueResult>;
export type IssueRepository = Omit<IssueTarget, "number" | "threadId" | "machine" | "expectedAccountId"> & { title: string };
const unknown = (error: unknown): boolean => typeof error === "object" && error !== null && (("reason" in error && error.reason === "unknown_outcome") || ("code" in error && error.code === "unknown_outcome"));

export type CreatedIssue = { number: number; url: string };

/** `repository: null`: two texts for different ones came together (joinKept.ts), so the person has to choose. */
type NewIssueDraft = { readonly title: string; readonly body: string; readonly repository: IssueRepository | null };
/** One repository in one folder. */
const repositoryKey = (repository: IssueRepository) => JSON.stringify([repository.cwd, issueRepositoryName(repository)]);

export function IssueCreatedNotice({ issue }: { issue: CreatedIssue }) {
  const t = useWebT();
  return <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.issueCreated", { number: issue.number })} {issue.url ? <a className="text-foreground underline" href={issue.url} target="_blank" rel="noopener noreferrer">{t("pullRequestPanel.issueOpenCreated")}</a> : null}</p>;
}

/**
 * `labelClassName` may hide the visible label (e.g. at narrow widths); a tooltip then names the button.
 * `inlineNotice={false}` leaves the "issue created" notice to the caller (`onCreated` receives the issue), so a
 * toolbar row never grows by the notice. `place` names where the button stands: a half-written issue waits there.
 * `online={false}` keeps an open form and only stops sending.
 */
export function NewIssueButton({ repositories, execute, onCreated, labelClassName, inlineNotice = true, place = "", online = true }: { repositories: readonly IssueRepository[]; execute: IssueExecute; onCreated?: ((issue: CreatedIssue) => void) | undefined; labelClassName?: string | undefined; inlineNotice?: boolean | undefined; place?: string; online?: boolean }) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [opening, setOpening] = useState(0);
  const [draft, setDraft] = useKeptText<NewIssueDraft>(keptPlace("new-issue", place));
  const title = draft?.title ?? "", body = draft?.body ?? "";
  const [labels, setLabels] = useState<string[]>([]);
  const [assignees, setAssignees] = useState<string[]>([]);
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<{ of: string; candidates: IssueCandidates | null } | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [created, setCreated] = useState<CreatedIssue | null>(null);
  const sequence = useRef(0);
  const writing = useRef(false);
  // The repository is remembered itself, never its place in the list: the list changes under an open form, and the text
  // must not go to another repository. `repository` is the remembered one while the list has it. null: the person has to choose.
  const [picked, setPicked] = useState<IssueRepository | null>(null);
  const wanted = draft ? draft.repository : picked;
  const wantedKey = wanted ? repositoryKey(wanted) : "";
  const repository = repositories.find((item) => repositoryKey(item) === wantedKey);
  const of = JSON.stringify([opening, wantedKey]);
  const loaded = useIssueOptions(execute, open && repository ? { ...repository, number: 1 } : null, { of, ready: online, candidates: true });
  const capabilities = loaded.capabilities;
  const candidates = repository && found?.of === of ? found.candidates : loaded.candidates;
  const startOver = () => { sequence.current++; setLabels([]); setAssignees([]); setQuery(""); setMessage(null); };
  const choose = (key: string) => {
    const next = repositories.find((item) => repositoryKey(item) === key);
    if (!next) return;
    startOver(); setPicked(next); setDraft((current) => current && { ...current, repository: next });
  };
  // A kept draft opens on the repository it was written for, a new one on the first.
  const openForm = () => { startOver(); setOpen(true); setOpening((count) => count + 1); setCreated(null); setPicked(repositories[0] ?? null); };
  const write = (patch: Partial<NewIssueDraft>) => setDraft({ title, body, repository: wanted, ...patch });
  const toggle = (value: string, selectedValues: string[], update: (values: string[]) => void) => update(selectedValues.includes(value) ? selectedValues.filter((item) => item !== value) : [...selectedValues, value]);
  const createState = useSyncExternalStore(subscribeIssueCreates, () => issueCreateState(repository), () => null);
  const search = () => {
    if (!repository || !capabilities || !query.trim()) return;
    const id = ++sequence.current;
    setFound({ of, candidates: null }); setMessage(null);
    void execute({ ...repository, number: 1, expectedAccountId: capabilities.accountId }, { kind: "candidates", query: query.trim() }).then((options) => { if (sequence.current === id && options.kind === "candidates") setFound({ of, candidates: options }); }, () => { if (sequence.current === id) setMessage(t("pullRequestPanel.issueLoadFailed")); });
  };
  return <>
    {created && inlineNotice ? <IssueCreatedNotice issue={created} /> : null}
    {labelClassName === undefined ? <Button size="sm" variant="outline" disabled={!online || repositories.length === 0} onClick={openForm}><PlusIcon aria-hidden className="size-3.5" />{t("pullRequestPanel.issueNew")}</Button>
      : <Tooltip><TooltipTrigger render={<Button size="sm" variant="outline" disabled={!online || repositories.length === 0} onClick={openForm} />}><PlusIcon aria-hidden className="size-3.5" /><span className={labelClassName}>{t("pullRequestPanel.issueNew")}</span></TooltipTrigger><TooltipPopup side="bottom">{t("pullRequestPanel.issueNew")}</TooltipPopup></Tooltip>}
    <Dialog open={open} onOpenChange={(next) => { if (!busy) { setOpen(next); if (!next) sequence.current++; } }}>
      <DialogPopup><DialogHeader><DialogTitle>{t("pullRequestPanel.issueNew")}</DialogTitle><DialogDescription>{t("pullRequestPanel.issueNewDescription")}</DialogDescription></DialogHeader>
        <DialogPanel><div className="space-y-3">
          <label className="block text-xs">{t("pullRequestPanel.issueRepository")}<select disabled={busy} className="w-full rounded-sm border border-border bg-background p-2" value={wantedKey} onChange={(event) => choose(event.target.value)}>{repository ? null : <option value={wantedKey} disabled>{wanted ? <>{wanted.title} · {wanted.repository} ({t("pullRequestPanel.unavailableShort")})</> : t("pullRequestPanel.issueChooseRepository")}</option>}{repositories.map((item) => <option key={repositoryKey(item)} value={repositoryKey(item)}>{item.title} · {item.repository}</option>)}</select></label>
          {wanted && !repository ? <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.issueRepositoryUnavailable")}</p> : null}
          <label className="block text-xs">{t("pullRequestPanel.issueTitle")}<input aria-label={t("pullRequestPanel.issueTitle")} className="w-full rounded-sm border border-border bg-background p-2" maxLength={1024} value={title} onChange={(event) => write({ title: event.target.value })} /></label>
          <label className="block text-xs">{t("pullRequestPanel.issueDescription")}<textarea aria-label={t("pullRequestPanel.issueDescription")} className="w-full rounded-sm border border-border bg-background p-2" maxLength={65536} value={body} onChange={(event) => write({ body: event.target.value })} /></label>
          {capabilities?.metadata ? <div className="flex gap-2"><input aria-label={t("pullRequestPanel.issueSearchCandidates")} className="min-w-0 flex-1 rounded-sm border border-border bg-background p-2 text-xs" maxLength={100} value={query} onChange={(event) => setQuery(event.target.value)} /><Button size="xs" variant="outline" disabled={busy || !query.trim()} onClick={search}>{t("pullRequestPanel.issueSearchCandidates")}</Button></div> : null}
          {candidates ? <><fieldset><legend>{t("pullRequestPanel.issueLabels")}</legend>{Array.from(new Set([...labels, ...candidates.labels])).map((name) => <label key={name} className="mr-2 text-xs"><input type="checkbox" disabled={busy || (labels.length >= 30 && !labels.includes(name))} checked={labels.includes(name)} onChange={() => toggle(name, labels, setLabels)} /> {name}</label>)}</fieldset><fieldset><legend>{t("pullRequestPanel.issueAssignees")}</legend>{Array.from(new Set([...assignees, ...candidates.assignees])).map((name) => <label key={name} className="mr-2 text-xs"><input type="checkbox" disabled={busy || (assignees.length >= 30 && !assignees.includes(name))} checked={assignees.includes(name)} onChange={() => toggle(name, assignees, setAssignees)} /> {name}</label>)}</fieldset>{candidates.truncated ? <p className="text-xs">{t("pullRequestPanel.issueCandidatesTruncated")}</p> : null}</> : null}
          {createState === "unknown" ? <p role="alert" className="text-xs text-destructive">{t("pullRequestPanel.issueUnknownRefresh")}</p> : message ?? (loaded.failed ? t("pullRequestPanel.issueLoadFailed") : null) ? <p role="alert" className="text-xs text-destructive">{message ?? t("pullRequestPanel.issueLoadFailed")}</p> : null}
        </div></DialogPanel>
        <DialogFooter><Button variant="outline" disabled={busy} onClick={() => setOpen(false)}>{t("settings.archived.cancel")}</Button><Button disabled={busy || !online || !!createState || !repository || !capabilities?.create || !title.trim()} onClick={() => {
          if (!repository || !capabilities || writing.current) return;
          const attempt = beginIssueCreate(repository, title, capabilities.accountId);
          if (!attempt) return;
          writing.current = true; setBusy(true); setMessage(null);
          void execute({ ...repository, number: 1, expectedAccountId: capabilities.accountId }, { kind: "create", title, body, ...(labels.length ? { labels } : {}), ...(assignees.length ? { assignees } : {}) }).then((result) => {
            if (result.kind !== "created" || !Number.isSafeInteger(result.number) || result.number < 1) throw Object.assign(new Error("invalid result"), { code: "unknown_outcome" });
            let url = "";
            try { const parsed = new URL(result.url), expected = new URL(`https://${repository.host}`); if (parsed.protocol === "https:" && parsed.origin === expected.origin && !parsed.username && !parsed.password && !parsed.search && !parsed.hash && parsed.pathname.toLowerCase() === `/${repository.repository}/issues/${result.number}`.toLowerCase()) url = parsed.href; } catch { /* A malformed link is never rendered. */ }
            if (!url) throw Object.assign(new Error("invalid result"), { code: "unknown_outcome" });
            finishIssueCreate(repository, attempt, false); setCreated({ number: result.number, url }); setOpen(false); setDraft(unlessChanged(draft)); onCreated?.({ number: result.number, url });
          }).catch((error: unknown) => { const isUnknown = unknown(error); finishIssueCreate(repository, attempt, isUnknown); setMessage(t(isUnknown ? "pullRequestPanel.issueUnknown" : "pullRequestPanel.issueWriteFailed")); }).finally(() => { writing.current = false; setBusy(false); });
        }}>{t("pullRequestPanel.issueCreate")}</Button></DialogFooter>
      </DialogPopup>
    </Dialog>
  </>;
}

type IssueFields = { title: string; body: string; labels: string[]; assignees: string[] };
/** An edit in work and the issue it started from. */
type IssueEdit = IssueFields & { readonly base: IssueFields };
const FIELDS = ["title", "body", "labels", "assignees"] as const;
const sameField = (a: string | string[], b: string | string[]) => typeof a === "string" || typeof b === "string" ? a === b : JSON.stringify([...a].sort()) === JSON.stringify([...b].sort());
const touched = (edit: IssueEdit, field: typeof FIELDS[number]) => !sameField(edit[field], edit.base[field]);
const editOf = (issue: IssueFields): IssueEdit => ({ ...issue, base: issue });
/** What was changed stays; the rest follows the issue as it is now. */
function resumeEdit(edit: IssueEdit | undefined, issue: IssueFields): IssueEdit {
  if (!edit) return editOf(issue);
  const untouched = Object.fromEntries(FIELDS.filter((field) => !touched(edit, field)).map((field) => [field, issue[field]]));
  return { ...edit, ...untouched, base: { ...edit.base, ...untouched } };
}

export function IssueDetailActions({ target, state, execute, onChanged, issue, blocked: blockedNow = false, online = true, onUncertain, onPendingChange, allowMetadata = true }: { target: IssueTarget; state: "open" | "closed"; execute: IssueExecute; onChanged: () => void; issue?: IssueFields | undefined; blocked?: boolean; online?: boolean; onUncertain?: (() => void) | undefined; onPendingChange?: ((pending: boolean) => void) | undefined; allowMetadata?: boolean }) {
  const t = useWebT();
  const blocked = blockedNow || !online;
  const thing = [target.machine?.nodeId, target.host.toLowerCase(), target.repository.toLowerCase(), target.number] as const;
  const caps = useIssueOptions(execute, target, { of: JSON.stringify([target.cwd, target.threadId, ...thing]), again: state }).capabilities;
  const [keptComment, setComment] = useKeptText<string>(keptPlace("issue-comment", ...thing));
  const comment = keptComment ?? "";
  const [confirm, setConfirm] = useState(false);
  const [reason, setReason] = useState<"completed" | "not_planned">("completed");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [uncertain, setUncertain] = useState(false);
  const writing = useRef(false);
  const [editing, setEditing] = useState(false);
  const [edit, setEdit] = useKeptText<IssueEdit>(keptPlace("issue-edit", ...thing));
  const editTitle = edit?.title ?? "", editBody = edit?.body ?? "", editLabels = edit?.labels ?? [], editAssignees = edit?.assignees ?? [];
  const change = (patch: Partial<IssueFields>) => setEdit((current) => current && { ...current, ...patch });
  const [options, setOptions] = useState<Extract<IssueResult, { kind: "candidates" }> | null>(null);
  const [editQuery, setEditQuery] = useState("");
  const editSequence = useRef(0);
  const submit = (input: IssueInput) => {
    if (!caps || writing.current || blocked) return;
    writing.current = true; onPendingChange?.(true); setBusy(true); setMessage(null);
    void execute({ ...target, expectedAccountId: caps.accountId }, input).then((result) => { if (result.kind !== "applied") throw Object.assign(new Error("invalid result"), { code: "unknown_outcome" }); if (input.kind === "comment") setComment(unlessChanged(keptComment)); if (input.kind === "update") setEdit(unlessChanged(edit)); setConfirm(false); setEditing(false); onChanged(); }).catch((error: unknown) => { const isUnknown = unknown(error); setUncertain(isUnknown); if (isUnknown) onUncertain?.(); setMessage(t(isUnknown ? "pullRequestPanel.issueUnknown" : "pullRequestPanel.issueWriteFailed")); }).finally(() => { writing.current = false; onPendingChange?.(false); setBusy(false); });
  };
  if (!caps) return null;
  const labelsDirty = !!edit && touched(edit, "labels");
  const assigneesDirty = !!edit && touched(edit, "assignees");
  const titleDirty = !!edit && touched(edit, "title");
  const bodyDirty = !!edit && touched(edit, "body");
  const changedMeanwhile = !!edit && !!issue && FIELDS.some((field) => touched(edit, field) && !sameField(issue[field], edit.base[field]) && !sameField(issue[field], edit[field]));
  const metadataDirty = labelsDirty || assigneesDirty;
  return <div className="mt-2 space-y-2">
    {caps.comment ? <textarea aria-label={t("pullRequestPanel.issueComment")} className="w-full rounded-sm border border-border bg-background p-2 text-xs" maxLength={65536} value={comment} onChange={(event) => setComment(event.target.value || undefined)} /> : null}
    <div className="flex flex-wrap gap-2">
    {caps.comment ? <Button size="xs" variant="outline" disabled={busy || uncertain || blocked || !comment.trim()} onClick={() => submit({ kind: "comment", body: comment })}>{t("pullRequestPanel.issuePostComment")}</Button> : null}
    {caps.update && issue ? <Button size="xs" variant="outline" disabled={busy || uncertain || blocked} onClick={() => {
      const sequence = ++editSequence.current;
      setEdit((current) => resumeEdit(current, issue)); setEditQuery(""); setOptions(null); setMessage(null); setEditing(true);
      if (caps.metadata && allowMetadata) void execute({ ...target, expectedAccountId: caps.accountId }, { kind: "candidates" }).then((result) => { if (sequence === editSequence.current && result.kind === "candidates") setOptions(result); }, () => { if (sequence === editSequence.current) setMessage(t("pullRequestPanel.issueLoadFailed")); });
    }}>{t("pullRequestPanel.issueEdit")}</Button> : null}
    {(state === "open" ? caps.close : caps.reopen) ? <Button size="xs" variant="outline" disabled={busy || uncertain || blocked} onClick={() => setConfirm(true)}>{t(state === "open" ? "pullRequestPanel.issueCloseAction" : "pullRequestPanel.issueReopen")}</Button> : null}
    </div>
    {message && !confirm && !editing ? <p role="alert" className="text-xs text-destructive">{message}</p> : null}
    <Dialog open={editing} onOpenChange={(open) => { if (!busy) { setEditing(open); if (!open) editSequence.current++; } }}><DialogPopup><DialogHeader><DialogTitle>{t("pullRequestPanel.issueEdit")}</DialogTitle><DialogDescription>{t("pullRequestPanel.issueEditDescription")}</DialogDescription></DialogHeader><DialogPanel><div className="space-y-3"><label className="block text-xs">{t("pullRequestPanel.issueTitle")}<input aria-label={t("pullRequestPanel.issueTitle")} className="w-full rounded-sm border border-border bg-background p-2" maxLength={1024} value={editTitle} onChange={(event) => change({ title: event.target.value })} /></label><label className="block text-xs">{t("pullRequestPanel.issueDescription")}<textarea aria-label={t("pullRequestPanel.issueDescription")} className="w-full rounded-sm border border-border bg-background p-2" maxLength={65536} value={editBody} onChange={(event) => change({ body: event.target.value })} /></label>{caps.metadata && allowMetadata ? <div className="flex gap-2"><input aria-label={t("pullRequestPanel.issueSearchCandidates")} className="min-w-0 flex-1 rounded-sm border border-border bg-background p-2 text-xs" maxLength={100} value={editQuery} onChange={(event) => setEditQuery(event.target.value)} /><Button size="xs" variant="outline" disabled={busy || !editQuery.trim()} onClick={() => { const sequence = ++editSequence.current; setOptions(null); setMessage(null); void execute({ ...target, expectedAccountId: caps.accountId }, { kind: "candidates", query: editQuery.trim() }).then((result) => { if (sequence === editSequence.current && result.kind === "candidates") setOptions(result); }, () => { if (sequence === editSequence.current) setMessage(t("pullRequestPanel.issueLoadFailed")); }); }}>{t("pullRequestPanel.issueSearchCandidates")}</Button></div> : null}{options ? <><fieldset><legend>{t("pullRequestPanel.issueLabels")}</legend>{Array.from(new Set([...editLabels, ...options.labels])).map((name) => <label key={name} className="mr-2 text-xs"><input type="checkbox" checked={editLabels.includes(name)} disabled={busy || (editLabels.length >= 30 && !editLabels.includes(name))} onChange={() => change({ labels: editLabels.includes(name) ? editLabels.filter((item) => item !== name) : [...editLabels, name] })} /> {name}</label>)}</fieldset><fieldset><legend>{t("pullRequestPanel.issueAssignees")}</legend>{Array.from(new Set([...editAssignees, ...options.assignees])).map((name) => <label key={name} className="mr-2 text-xs"><input type="checkbox" checked={editAssignees.includes(name)} disabled={busy || (editAssignees.length >= 30 && !editAssignees.includes(name))} onChange={() => change({ assignees: editAssignees.includes(name) ? editAssignees.filter((item) => item !== name) : [...editAssignees, name] })} /> {name}</label>)}</fieldset>{options.truncated ? <p className="text-xs">{t("pullRequestPanel.issueCandidatesTruncated")}</p> : null}</> : null}{changedMeanwhile && !busy ? <p role="status" className="text-xs text-muted-foreground">{t("common.keptTextChanged")} <Button size="xs" variant="outline" onClick={() => issue && setEdit(editOf(issue))}>{t("common.keptTextUseNew")}</Button></p> : null}{message ? <p role="alert" className="text-xs text-destructive">{message}</p> : null}</div></DialogPanel><DialogFooter><Button variant="outline" disabled={busy} onClick={() => { setEditing(false); setEdit(undefined); }}>{t("settings.archived.cancel")}</Button><Button disabled={busy || uncertain || blocked || !editTitle.trim() || !(titleDirty || bodyDirty || metadataDirty) || (metadataDirty && !options)} onClick={() => submit({ kind: "update", ...(titleDirty ? { title: editTitle } : {}), ...(bodyDirty ? { body: editBody } : {}), ...(labelsDirty ? { labels: editLabels } : {}), ...(assigneesDirty ? { assignees: editAssignees } : {}) })}>{t(changedMeanwhile ? "common.keptTextReplace" : "pullRequestPanel.issueSave")}</Button></DialogFooter></DialogPopup></Dialog>
    <AlertDialog open={confirm} onOpenChange={(open) => { if (!busy) setConfirm(open); }}><AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{t(state === "open" ? "pullRequestPanel.issueConfirmClose" : "pullRequestPanel.issueConfirmReopen")}</AlertDialogTitle><AlertDialogDescription>{t("pullRequestPanel.issueConfirmDescription")}</AlertDialogDescription></AlertDialogHeader>{state === "open" ? <label className="block px-6 text-xs">{t("pullRequestPanel.issueReason")}<select className="w-full rounded-sm border border-border bg-background p-2" value={reason} onChange={(event) => setReason(event.target.value === "not_planned" ? "not_planned" : "completed")}><option value="completed">{t("pullRequestPanel.issueCompleted")}</option><option value="not_planned">{t("pullRequestPanel.issueNotPlanned")}</option></select></label> : null}{message ? <p role="alert" className="px-6 text-xs text-destructive">{message}</p> : null}<AlertDialogFooter><Button variant="outline" disabled={busy} onClick={() => setConfirm(false)}>{t("settings.archived.cancel")}</Button><Button disabled={busy || uncertain || blocked} onClick={() => submit(state === "open" ? { kind: "state", state: "closed", stateReason: reason } : { kind: "state", state: "open", stateReason: "reopened" })}>{t(state === "open" ? "pullRequestPanel.issueConfirmClose" : "pullRequestPanel.issueConfirmReopen")}</Button></AlertDialogFooter></AlertDialogPopup></AlertDialog>
  </div>;
}
