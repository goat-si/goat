import { useState, type FormEvent } from "react";
import { useWebT } from "../i18n";
import { HostErrorText } from "../i18n/HostErrorText";
import { isKnownWorktreeMcpSetupScriptStatus, type WorktreeMcpHandoffResult } from "@goat2/contracts-rs";

type HandoffCommand = (body: { type: "handoff_worktree"; threadId: string; branch: string }) => Promise<{ ok: boolean; error?: { message?: string }; value?: { worktreeHandoff?: WorktreeMcpHandoffResult } }>;

/** Create a managed worktree for an idle thread that is still in its root workspace. */
export function WorktreeHandoff({ threadId, command, onComplete }: { threadId: string; command: HandoffCommand; onComplete: (result: WorktreeMcpHandoffResult) => void }) {
  const t = useWebT();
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
    } catch (error) { setMessage(error instanceof Error ? error.message : t("handoff.worktreeFailed")); }
    finally { setPending(false); }
  }
  return <details><summary>{t("handoff.createForThread")}</summary><form onSubmit={submit}>
    <label>{t("handoff.newBranch")} <input value={branch} onChange={event => setBranch(event.target.value)} required disabled={pending || done} /></label>
    <button type="submit" disabled={pending || done}>{t(pending ? "handoff.creating" : "handoff.create")}</button>
    {message && <p role={done ? "status" : "alert"}>{done ? message : <HostErrorText message={message} />}</p>}
  </form></details>;
}

/** The binding succeeded even if its setup script did not. Keep the result outside the form's lifetime. */
export function WorktreeHandoffResult({ result, onDismiss }: { result: WorktreeMcpHandoffResult; onDismiss: () => void }) {
  const t = useWebT();
  const setup = result.setupScript;
  const failed = isKnownWorktreeMcpSetupScriptStatus(setup) && (setup.status === "failed" || (setup.status === "completed" && setup.exitCode !== 0));
  return <div role={failed ? "alert" : "status"}>
    <span>{t("handoff.worktreeCreated")}</span>
    {failed && <div>
      <span>{t("handoff.setupFailed")}</span>
      {setup.scriptName && <span> {setup.scriptName}</span>}
      {setup.status === "failed" && <p>{setup.detail}</p>}
      {setup.status === "completed" && <><p>{t("handoff.setupExit", { code: setup.exitCode })}</p>{setup.outputTail && <pre>{setup.outputTail}</pre>}</>}
    </div>}
    <button type="button" onClick={onDismiss} aria-label={t("thread.dismiss")}>×</button>
  </div>;
}
