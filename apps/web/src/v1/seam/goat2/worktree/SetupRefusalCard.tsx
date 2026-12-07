import { HostErrorText } from "../../../../i18n/HostErrorText";
import { useWebT } from "../../../../i18n/index.ts";

/** What a refused preparation asks a person to approve (the item's `reason`). */
export type SetupRefusalKind = "setup_script" | "worktree_hook";

export interface SetupRefusalCardProps {
  readonly name: string;
  readonly command: string;
  readonly digest: string;
  readonly kind?: SetupRefusalKind | undefined;
  readonly busy: boolean;
  readonly error?: string | null;
  readonly worktreePath?: string | null | undefined;
  readonly branch?: string | null | undefined;
  /** Approve & Run: records the shown digest on the host, then retries (`approve_worktree_script`). */
  readonly onApprove?: (() => void) | null | undefined;
  readonly onSkip: (() => void) | null;
  readonly onCancel: (() => void) | null;
}

/** Displays the setup script or Git hook that prevented workspace preparation, with the person's choices. */
export function SetupRefusalCard({ name, command, digest, kind = "setup_script", busy, error, worktreePath, branch, onApprove, onSkip, onCancel }: SetupRefusalCardProps) {
  const t = useWebT();
  const hook = kind === "worktree_hook";
  const description = onApprove
    ? t(hook ? "worktree.setupRefusal.hookDescription" : "worktree.setupRefusal.approveDescription")
    : hook ? t("worktree.setupRefusal.hookRemote")
    : t(onSkip ? "worktree.setupRefusal.description" : "worktree.setupRefusal.remote");
  const title = t(hook ? "worktree.setupRefusal.hookTitle" : "worktree.setupRefusal.title");
  return (
    <section aria-label={title} aria-busy={busy || undefined} className="ms-7 my-2 rounded-lg border border-border bg-muted/40 p-3 text-sm" data-setup-refusal="">
      <h3 className="font-medium">{title}</h3>
      <p className="mt-1 text-muted-foreground">{description}</p>
      <dl className="mt-2 grid gap-2">
        <div><dt className="text-xs text-muted-foreground">{t(hook ? "worktree.setupRefusal.hookName" : "worktree.setupRefusal.name")}</dt><dd className="break-words font-mono">{name}</dd></div>
        <div><dt className="text-xs text-muted-foreground">{t(hook ? "worktree.setupRefusal.hookPath" : "worktree.setupRefusal.command")}</dt><dd><pre className="whitespace-pre-wrap break-all font-mono">{command}</pre></dd></div>
        <div><dt className="text-xs text-muted-foreground">{t("worktree.setupRefusal.digest")}</dt><dd className="break-all font-mono" data-setup-digest="">{onApprove ? digest : digest.slice(0, 12)}</dd></div>
      </dl>
      {onApprove ? <p className="mt-2 text-xs text-muted-foreground">{t("worktree.setupRefusal.previewNote")}</p> : null}
      {onCancel && worktreePath ? <p className="mt-2 text-muted-foreground">{t("worktree.setupRefusal.cleanup", { path: worktreePath })}</p> : null}
      {onCancel && branch ? <p className="mt-1 text-muted-foreground">{t("worktree.setupRefusal.branchKept", { branch })}</p> : null}
      {error ? <p role="alert" className="mt-2 text-destructive"><HostErrorText message={error} /></p> : null}
      <div className="mt-3 flex flex-wrap gap-2">
        {onApprove ? <button type="button" className="rounded border border-border px-3 py-1 font-medium" disabled={busy} onClick={onApprove}>{t("worktree.setupRefusal.approve")}</button> : null}
        {onSkip && !hook ? <button type="button" className="rounded border border-border px-3 py-1" disabled={busy} onClick={onSkip}>{t("worktree.setupRefusal.skip")}</button> : null}
        {onCancel ? <button type="button" className="rounded border border-border px-3 py-1" disabled={busy} onClick={onCancel}>{t("worktree.setupRefusal.cancel")}</button> : null}
      </div>
    </section>
  );
}
