import { useState, type FormEvent } from "react";
import { useWebT } from "../i18n/index.ts";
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
    } catch (error) {
      // Inline cleanup as finally did, also when reporting the error throws (React Compiler cannot lower finally).
      try { setMessage(error instanceof Error ? error.message : t("handoff.worktreeFailed")); }
      catch (reportError) { setPending(false); throw reportError; }
    }
    setPending(false);
  }
  return <details style={{ border: "1px solid var(--goat2-border)", borderRadius: 9, backgroundColor: "var(--goat2-surface-subtle)", padding: "8px 12px", fontSize: 12.5, color: "var(--goat2-ink)" }}>
    <summary style={{ cursor: "pointer", fontWeight: 500, color: "var(--goat2-ink)", listStylePosition: "inside" }}>{t("handoff.createForThread")}</summary>
    <form onSubmit={submit} style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8, marginTop: 10 }}>
      <label style={{ display: "inline-flex", alignItems: "center", gap: 8, flex: "1 1 200px", color: "var(--goat2-muted)", fontSize: 12 }}>
        <span>{t("handoff.newBranch")}</span>
        <input className="goat2-input-field" style={{ flex: 1, minWidth: 140 }} value={branch} onChange={event => setBranch(event.target.value)} required disabled={pending || done} />
      </label>
      <button type="submit" className="goat2-btn goat2-btn--primary goat2-btn--sm" disabled={pending || done}>{t(pending ? "handoff.creating" : "handoff.create")}</button>
      {message && <p role={done ? "status" : "alert"} style={{ flexBasis: "100%", margin: "2px 0 0", fontSize: 12, color: done ? "var(--goat2-muted)" : "var(--goat2-danger-text)" }}>{done ? message : <HostErrorText message={message} />}</p>}
    </form>
  </details>;
}

/** The binding succeeded even if its setup script did not. Keep the result outside the form's lifetime. */
export function WorktreeHandoffResult({ result, onDismiss }: { result: WorktreeMcpHandoffResult; onDismiss: () => void }) {
  const t = useWebT();
  const setup = result.setupScript;
  const failed = isKnownWorktreeMcpSetupScriptStatus(setup) && (setup.status === "failed" || (setup.status === "completed" && setup.exitCode !== 0));
  return <div role={failed ? "alert" : "status"} style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 10, padding: "10px 12px", borderRadius: 9, border: `1px solid ${failed ? "var(--goat2-danger-border)" : "var(--goat2-border)"}`, backgroundColor: "var(--goat2-surface-subtle)", color: "var(--goat2-ink)", fontSize: 12.5, lineHeight: "18px" }}>
    <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0, flex: 1 }}>
      <span style={{ fontWeight: 500 }}>{t("handoff.worktreeCreated")}</span>
      {failed && <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <div style={{ color: "var(--goat2-danger-text)", fontWeight: 500 }}>
          <span>{t("handoff.setupFailed")}</span>
          {setup.scriptName && <span> {setup.scriptName}</span>}
        </div>
        {setup.status === "failed" && <p style={{ margin: 0, color: "var(--goat2-muted)" }}>{setup.detail}</p>}
        {setup.status === "completed" && <><p style={{ margin: 0, color: "var(--goat2-muted)" }}>{t("handoff.setupExit", { code: setup.exitCode })}</p>{setup.outputTail && <pre className="goat2-code-well" style={{ backgroundColor: "var(--surface-code-well)", maxHeight: 160 }}>{setup.outputTail}</pre>}</>}
      </div>}
    </div>
    <button type="button" className="goat2-btn goat2-btn--icon" onClick={onDismiss} aria-label={t("thread.dismiss")}>×</button>
  </div>;
}
