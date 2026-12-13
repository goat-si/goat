// Adapted from GOAT 1 PullRequestThreadDialog.tsx @ 916b5ccc1b2 for a resolved PR in GOAT 2.
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { Button } from "./ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "./ui/dialog";

export function PullRequestThreadDialog({
  open,
  onOpenChange,
  summary,
  canLocal,
  canWorktree,
  pending,
  mode,
  message,
  prepared,
  started,
  onPrepare,
  onOpenStarted,
  onCheckoutAgain,
  worktreeUnavailableOn,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  summary: PullRequestSummary;
  canLocal: boolean;
  canWorktree: boolean;
  pending: boolean;
  mode: "local" | "worktree" | null;
  message: string | null;
  prepared: boolean;
  started: boolean;
  onPrepare: (mode: "local" | "worktree") => void;
  onOpenStarted: () => void;
  onCheckoutAgain: () => void;
  worktreeUnavailableOn?: string | undefined;
}) {
  const t = useWebT();
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!pending) onOpenChange(next);
      }}
    >
      <DialogPopup className="max-w-xl" showCloseButton={!pending}>
        <DialogHeader>
          <DialogTitle>{t("pullRequest.checkoutTitle")}</DialogTitle>
          <DialogDescription>{t("pullRequest.checkoutDescription")}</DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <div className="rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] p-3">
            <div className="flex items-start justify-between gap-3">
              <div className="min-w-0">
                <p className="truncate font-medium text-sm">{summary.title}</p>
                <p className="truncate text-muted-foreground text-xs tabular-nums">
                  #{summary.number} · {t("pullRequest.branchInto", { head: summary.headBranch, base: summary.baseBranch })}
                </p>
              </div>
              <span className="shrink-0 text-xs capitalize text-muted-foreground">{summary.state}</span>
            </div>
          </div>
          {worktreeUnavailableOn ? (
            <p className="mt-2 text-xs text-muted-foreground">
              {t("pullRequest.worktreeUnavailableOn", { machine: worktreeUnavailableOn })}
            </p>
          ) : null}
          {message ? (
            <p role="alert" className="mt-2 text-xs text-[var(--signal-danger-text)]">
              {message}
            </p>
          ) : null}
        </DialogPanel>
        <DialogFooter>
          <Button type="button" variant="outline" size="sm" onClick={() => onOpenChange(false)} disabled={pending}>
            {t("pullRequest.cancel")}
          </Button>
          {started ? (
            <>
              <Button type="button" variant="outline" size="sm" disabled={pending || !canLocal} onClick={onCheckoutAgain}>
                {t("pullRequest.checkoutAgain")}
              </Button>
              <Button type="button" size="sm" onClick={onOpenStarted}>
                {t("pullRequest.openThread")}
              </Button>
            </>
          ) : prepared && mode ? (
            <Button
              type="button"
              size="sm"
              disabled={(mode === "worktree" ? !canWorktree : !canLocal) || pending}
              onClick={() => onPrepare(mode)}
            >
              {t("pullRequest.startThread")}
            </Button>
          ) : (
            <>
              <Button type="button" variant="outline" size="sm" onClick={() => onPrepare("local")} disabled={!canLocal || pending}>
                {pending && mode === "local" ? t("pullRequest.preparingLocal") : t("pullRequest.local")}
              </Button>
              <Button type="button" size="sm" onClick={() => onPrepare("worktree")} disabled={!canWorktree || pending}>
                {pending && mode === "worktree" ? t("pullRequest.preparingWorktree") : t("pullRequest.worktree")}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
