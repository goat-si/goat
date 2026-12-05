import { useState, type FormEvent } from "react";
import { useWebT } from "../i18n";
import { HostErrorText } from "../i18n/HostErrorText";

type HandoffCommand = (body: { type: "handoff_worktree"; threadId: string; branch: string }) => Promise<{ ok: boolean; error?: { message?: string } }>;

/** Create a managed worktree for an idle thread that is still in its root workspace. */
export function WorktreeHandoff({ threadId, command }: { threadId: string; command: HandoffCommand }) {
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
      if (result.ok) { setDone(true); setMessage(t("handoff.worktreeCreated")); }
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
