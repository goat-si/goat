import { createContext, useState } from "react";
import { SetupRefusalCard } from "./SetupRefusalCard.tsx";

export interface SetupRefusal { readonly name: string; readonly command: string; readonly digest: string }
export interface SetupRefusalActions {
  readonly refusal: SetupRefusal;
  readonly runId: string;
  readonly skip: (() => Promise<void>) | null;
  readonly cancel: (() => Promise<void>) | null;
  readonly worktreePath?: string | null;
  readonly branch?: string | null;
}
export const SetupRefusalContext = createContext<SetupRefusalActions | null>(null);

export function SetupRefusalPrompt({ actions }: { readonly actions: SetupRefusalActions }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const skip = actions.skip;
  const cancel = actions.cancel;
  const submit = async (action: () => Promise<void>) => {
    if (busy) return;
    setBusy(true); setError(null);
    try { await action(); } catch (err) { setError(err instanceof Error ? err.message : String(err)); }
    finally { setBusy(false); }
  };
  return <SetupRefusalCard {...actions.refusal} busy={busy} error={error} worktreePath={actions.worktreePath} branch={actions.branch}
    onSkip={skip ? () => void submit(skip) : null} onCancel={cancel ? () => void submit(cancel) : null} />;
}
