import { createContext, useState } from "react";
import { SetupRefusalCard, type SetupRefusalKind } from "./SetupRefusalCard.tsx";

export interface SetupRefusal { readonly name: string; readonly command: string; readonly digest: string; readonly kind?: SetupRefusalKind }
export interface SetupRefusalActions {
  readonly refusal: SetupRefusal;
  readonly runId: string;
  /** Approve & Run; null when this device cannot approve (a remote thread on a host without remoteWorktreeScripts). */
  readonly approve?: (() => Promise<void>) | null;
  readonly skip: (() => Promise<void>) | null;
  readonly cancel: (() => Promise<void>) | null;
  readonly worktreePath?: string | null;
  readonly branch?: string | null;
}
export const SetupRefusalContext = createContext<SetupRefusalActions | null>(null);

export interface SetupRefusalHandlers {
  readonly approve?: ((runId: string, digest: string) => Promise<void>) | null | undefined;
  readonly skip?: ((runId: string) => Promise<void>) | null | undefined;
  readonly cancel?: ((runId: string) => Promise<void>) | null | undefined;
}

/** The card's choices for a refusal the host offered for approval (`runId`: the refusal's own run). */
export function setupRefusalActions(
  refusal: Required<SetupRefusal>, runId: string, projectedRunId: string, handlers: SetupRefusalHandlers,
  workspace?: { readonly worktreePath: string | null; readonly branch: string | null },
): SetupRefusalActions {
  const { approve, skip, cancel } = handlers;
  return {
    refusal, runId: projectedRunId,
    approve: approve ? () => approve(runId, refusal.digest) : null,
    // A hook ran inside `git worktree add`: there is no setup step to skip.
    skip: skip && refusal.kind === "setup_script" ? () => skip(runId) : null,
    cancel: cancel ? () => cancel(runId) : null, ...workspace,
  };
}

// Outside the component: React Compiler does not compile try/finally.
async function submitSetupRefusal(
  action: () => Promise<void>,
  busy: boolean,
  setBusy: (busy: boolean) => void,
  setError: (error: string | null) => void,
) {
  if (busy) return;
  setBusy(true); setError(null);
  try { await action(); } catch (err) { setError(err instanceof Error ? err.message : String(err)); }
  finally { setBusy(false); }
}

export function SetupRefusalPrompt({ actions }: { readonly actions: SetupRefusalActions }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const approve = actions.approve ?? null;
  const skip = actions.skip;
  const cancel = actions.cancel;
  const submit = (action: () => Promise<void>) => submitSetupRefusal(action, busy, setBusy, setError);
  return <SetupRefusalCard {...actions.refusal} busy={busy} error={error} worktreePath={actions.worktreePath} branch={actions.branch}
    onApprove={approve ? () => void submit(approve) : null}
    onSkip={skip ? () => void submit(skip) : null} onCancel={cancel ? () => void submit(cancel) : null} />;
}
