import { HostErrorText } from "../../../../i18n/HostErrorText";
import { useWebT } from "../../../../i18n/index.ts";

export interface SetupRefusalCardProps {
  readonly name: string;
  readonly command: string;
  readonly digest: string;
  readonly busy: boolean;
  readonly error?: string | null;
  readonly worktreePath?: string | null | undefined;
  readonly branch?: string | null | undefined;
  readonly onSkip: (() => void) | null;
  readonly onCancel: (() => void) | null;
}

/** Displays the setup script that prevented workspace preparation. */
export function SetupRefusalCard({ name, command, digest, busy, error, worktreePath, branch, onSkip, onCancel }: SetupRefusalCardProps) {
  const t = useWebT();
  return (
    <section aria-label={t("worktree.setupRefusal.title")} aria-busy={busy || undefined} className="ms-7 my-2 rounded-lg border border-border bg-muted/40 p-3 text-sm" data-setup-refusal="">
      <h3 className="font-medium">{t("worktree.setupRefusal.title")}</h3>
      <p className="mt-1 text-muted-foreground">{t(onSkip ? "worktree.setupRefusal.description" : "worktree.setupRefusal.remote")}</p>
      <dl className="mt-2 grid gap-2">
        <div><dt className="text-xs text-muted-foreground">{t("worktree.setupRefusal.name")}</dt><dd className="break-words font-mono">{name}</dd></div>
        <div><dt className="text-xs text-muted-foreground">{t("worktree.setupRefusal.command")}</dt><dd><pre className="whitespace-pre-wrap break-all font-mono">{command}</pre></dd></div>
        <div><dt className="text-xs text-muted-foreground">{t("worktree.setupRefusal.digest")}</dt><dd className="break-all font-mono">{digest.slice(0, 12)}</dd></div>
      </dl>
      {onCancel && worktreePath ? <p className="mt-2 text-muted-foreground">{t("worktree.setupRefusal.cleanup", { path: worktreePath })}</p> : null}
      {onCancel && branch ? <p className="mt-1 text-muted-foreground">{t("worktree.setupRefusal.branchKept", { branch })}</p> : null}
      {error ? <p role="alert" className="mt-2 text-destructive"><HostErrorText message={error} /></p> : null}
      <div className="mt-3 flex flex-wrap gap-2">
        {onSkip ? <button type="button" className="rounded border border-border px-3 py-1" disabled={busy} onClick={onSkip}>{t("worktree.setupRefusal.skip")}</button> : null}
        {onCancel ? <button type="button" className="rounded border border-border px-3 py-1" disabled={busy} onClick={onCancel}>{t("worktree.setupRefusal.cancel")}</button> : null}
      </div>
    </section>
  );
}
