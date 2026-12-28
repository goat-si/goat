// The local checkout branch of a thread column and its restore action (split from ThreadMode.tsx).
import { effectiveThreadCwd } from "../../host/threadCwd.ts";
import { useEffect, useState } from "react";
import type { ThreadCard } from "../../host/wire.ts";
import type { HostClient } from "../../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import "../../i18n/groups/threadView.ts";
import { webT } from "../../i18n/index.ts";

/** The current branch of a local thread's checkout, refreshed on workspace changes, and Restore branch (GOAT 1 branchMismatchBannerItem). */
export function useLocalCheckoutBranch({ client, card, snap, mounted, setError }: {
  readonly client: HostClient;
  readonly card: ThreadCard | null;
  readonly snap: { readonly connection: HostSnapshot["connection"] };
  readonly mounted: { readonly current: boolean };
  readonly setError: (message: string | null) => void;
}) {
  const [checkoutBranchState, setCheckoutBranchState] = useState<{ readonly cwd: string; readonly branch: string | null } | null>(null);
  const [restoringBranch, setRestoringBranch] = useState(false);
  const localBranchCwd =
    card && !card.machine && !card.workspace?.worktreePath && card.workspace?.branch
      ? effectiveThreadCwd(card)
      : null;
  // ratchet-allow react-effect-hooks -- Synchronize current local checkout branch from host VCS refs for GOAT 1 branchMismatchBannerItem.
  useEffect(() => {
    if (!localBranchCwd || snap.connection !== "open") return;
    let cancelled = false;
    const refresh = () => {
      void client.listRefs({ cwd: localBranchCwd, limit: 20 }).then((res) => {
        if (cancelled) return;
        const current = res.ok && res.value.isRepo ? (res.value.refs.find((ref) => ref.current)?.name ?? null) : null;
        setCheckoutBranchState({ cwd: localBranchCwd, branch: current });
      });
    };
    refresh();
    const off = typeof client.onWorkspaceChanged === "function"
      ? client.onWorkspaceChanged((changedCwd) => {
          if (changedCwd === localBranchCwd) refresh();
        })
      : null;
    return () => {
      cancelled = true;
      off?.();
    };
  }, [client, localBranchCwd, card?.workspace?.branch, snap.connection]);
  const currentCheckoutBranch =
    localBranchCwd !== null && checkoutBranchState?.cwd === localBranchCwd ? checkoutBranchState.branch : null;
  const handleRestoreBranch = (branch: string) => {
    if (!localBranchCwd || restoringBranch) return;
    setRestoringBranch(true);
    void client
      .gitCheckoutBranch({ cwd: localBranchCwd, branch })
      .then((res) => {
        if (!mounted.current) return;
        if (res.ok) {
          setCheckoutBranchState({ cwd: localBranchCwd, branch });
          setError(null);
        } else {
          setError(res.error?.message ?? webT("threadView.restoreBranchFailed"));
        }
      })
      .finally(() => {
        if (mounted.current) setRestoringBranch(false);
      });
  };
  return { currentCheckoutBranch, restoringBranch, handleRestoreBranch };
}
