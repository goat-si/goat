import { useId, useState, type FormEvent, type KeyboardEvent } from "react";
import { create } from "zustand";
import { isKnownWorktreeMcpSetupScriptStatus, type ThreadCard, type WorktreeMcpHandoffResult } from "@goat2/contracts-rs";
import { cn } from "~/lib/utils";
import { useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText";
import { preparationFailed } from "../host/store.ts";
import { cardActiveRun } from "../timeline/timelineHelpers.tsx";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl";
import { THREAD_DETAILS_PANEL_CHEVRON_CLASS, THREAD_DETAILS_PANEL_ICON_CLASS, THREAD_DETAILS_PANEL_LABEL_CLASS } from "../components/chat/threadDetailsPanelStyles";
import { ChevronDownIcon, GitBranchPlusIcon, XIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

type HandoffCommand = (body: { type: "handoff_worktree"; threadId: string; branch: string }) => Promise<{ ok: boolean; error?: { message?: string }; value?: { worktreeHandoff?: WorktreeMcpHandoffResult } }>;

/**
 * Whether a thread offers "Create worktree for this thread": it has a workspace but no worktree yet, is not archived and
 * runs nothing. A fenced thread or one whose workspace preparation failed runs nothing either.
 */
export function threadOffersWorktreeHandoff(card: ThreadCard | null | undefined): boolean {
  if (!card?.workspace || card.workspace.worktreePath || card.archivedAt) return false;
  if ((card.fenced !== undefined && card.fenced !== null) || preparationFailed(card)) return true;
  return cardActiveRun(card, []) === null;
}

/**
 * The last handoff's result, outside the form: the form leaves the thread details once the thread has its worktree, and
 * the result (a failed setup script among it) shows above that thread's composer until dismissed.
 */
export const useWorktreeHandoffFeedback = create<{
  readonly feedback: { readonly threadId: string; readonly result: WorktreeMcpHandoffResult } | null;
  readonly show: (threadId: string, result: WorktreeMcpHandoffResult) => void;
  readonly dismiss: () => void;
}>((set) => ({
  feedback: null,
  show: (threadId, result) => set({ feedback: { threadId, result } }),
  dismiss: () => set({ feedback: null }),
}));

/**
 * Create a managed worktree for an idle thread that is still in its root workspace: a row in the thread details'
 * workspace section that opens a branch form under it.
 */
export function WorktreeHandoff({ threadId, command, onComplete }: { threadId: string; command: HandoffCommand; onComplete: (result: WorktreeMcpHandoffResult) => void }) {
  const t = useWebT();
  const formId = useId();
  const [open, setOpen] = useState(false);
  const [branch, setBranch] = useState("");
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!branch.trim() || pending || done) return;
    setPending(true); setMessage(null);
    try {
      const result = await command({ type: "handoff_worktree", threadId, branch: branch.trim() });
      if (result.ok && result.value?.worktreeHandoff) { setDone(true); onComplete(result.value.worktreeHandoff); }
      else setMessage(result.error?.message ?? t("handoff.worktreeFailed"));
    } catch (error) {
      // Inline cleanup as finally did, also when reporting the error throws (React Compiler cannot lower finally).
      try { setMessage(error instanceof Error ? error.message : t("handoff.worktreeFailed")); }
      catch (reportError) { setPending(false); throw reportError; }
    }
    setPending(false);
  }
  // Escape folds the form back into its row (and stays there, so the details card does not close with it).
  function onFormKeyDown(event: KeyboardEvent<HTMLFormElement>) {
    if (event.key !== "Escape" || event.nativeEvent.isComposing || pending) return;
    event.preventDefault(); event.stopPropagation();
    const row = event.currentTarget.parentElement?.querySelector<HTMLButtonElement>("[data-worktree-handoff-row]");
    setOpen(false);
    row?.focus();
  }
  const imeForm = useImeSafeFormProps({ onKeyDown: onFormKeyDown });
  return <div data-worktree-handoff="">
    <ThreadDetailsControl part="row" multiline className="whitespace-normal" data-worktree-handoff-row="" aria-expanded={open} aria-controls={open ? formId : undefined} onClick={() => setOpen(!open)}>
      <GitBranchPlusIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
      <span className={cn("min-w-0 flex-1", THREAD_DETAILS_PANEL_LABEL_CLASS)}>{t("handoff.createForThread")}</span>
      <ChevronDownIcon className={cn(THREAD_DETAILS_PANEL_CHEVRON_CLASS, "transition-transform duration-[90ms]", open && "rotate-180")} aria-hidden />
    </ThreadDetailsControl>
    {open && <form id={formId} {...imeForm} onSubmit={submit} className="flex flex-col gap-2 px-2.5 pt-1 pb-2">
      <label className="flex flex-col gap-1 text-xs text-muted-foreground">
        <span>{t("handoff.newBranch")}</span>
        <Input size="sm" nativeInput autoFocus value={branch} onChange={(event) => setBranch(event.target.value)} required disabled={pending || done} />
      </label>
      <div className="flex justify-end">
        <Button type="submit" size="xs" disabled={pending || done}>{t(pending ? "handoff.creating" : "handoff.create")}</Button>
      </div>
      {message && <p role="alert" className="m-0 text-xs text-destructive"><HostErrorText message={message} /></p>}
    </form>}
  </div>;
}

/** The binding succeeded even if its setup script did not. Keep the result outside the form's lifetime. */
export function WorktreeHandoffResult({ result, onDismiss }: { result: WorktreeMcpHandoffResult; onDismiss: () => void }) {
  const t = useWebT();
  const setup = result.setupScript;
  const failed = isKnownWorktreeMcpSetupScriptStatus(setup) && (setup.status === "failed" || (setup.status === "completed" && setup.exitCode !== 0));
  return <div role={failed ? "alert" : "status"} data-worktree-handoff-result="" className={cn("flex items-start justify-between gap-2.5 rounded-(--radius-composer) border bg-muted/40 px-3.5 py-2 text-xs text-foreground", failed ? "border-destructive/40" : "border-border")}>
    <div className="flex min-w-0 flex-1 flex-col gap-1.5">
      <span className="font-medium">{t("handoff.worktreeCreated")}</span>
      {failed && <div className="flex flex-col gap-1">
        <div className="font-medium text-destructive">
          <span>{t("handoff.setupFailed")}</span>
          {setup.scriptName && <span> {setup.scriptName}</span>}
        </div>
        {setup.status === "failed" && <p className="m-0 text-muted-foreground">{setup.detail}</p>}
        {setup.status === "completed" && <><p className="m-0 text-muted-foreground">{t("handoff.setupExit", { code: setup.exitCode })}</p>{setup.outputTail && <pre className="goat2-code-well max-h-40" style={{ backgroundColor: "var(--surface-code-well)" }}>{setup.outputTail}</pre>}</>}
      </div>}
    </div>
    <Button type="button" variant="ghost" size="icon-xs" onClick={onDismiss} aria-label={t("thread.dismiss")}><XIcon aria-hidden /></Button>
  </div>;
}
