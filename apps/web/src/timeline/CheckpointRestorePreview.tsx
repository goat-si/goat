// GOAT 2: the file plan of a checkpoint restore (part 2-02 §3.1), shown in the rollback dialog before anything is
// written: what each file becomes, binary files, files edited outside GOAT, an expandable unified diff, and the
// restore safety gate's refusal when the thread does not own an isolated worktree.
import { useState } from "react";
import type { CheckpointRestorePlanFile } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import type { CheckpointPreview } from "../state/checkpointPlanRestore.ts";

const FILES_SHOWN = 8;
const DIFF_ID = "checkpoint-restore-diff";

export function CheckpointRestorePreview({
  preview,
  stale,
  onRetry,
  flat = false,
}: {
  readonly preview: CheckpointPreview | "loading";
  readonly stale: boolean;
  readonly onRetry: () => void;
  /** Inside an already bordered surface (the inline message editor): a recessed fill without a second border. */
  readonly flat?: boolean;
}) {
  const tr = useWebT();
  const [showDiff, setShowDiff] = useState(false);
  if (preview === "loading") {
    return (
      <p data-checkpoint-restore-preview-loading="" className="text-xs text-muted-foreground">
        {tr("rollback.preview.loading")}
      </p>
    );
  }
  if (preview.status === "error") {
    return (
      <p role="alert" className="text-xs text-muted-foreground">
        {tr("rollback.preview.failed")} · <button type="button" data-checkpoint-restore-preview-retry="" className="underline" onClick={onRetry}>{tr("rollback.dialog.retry")}</button>
      </p>
    );
  }
  if (preview.status === "refused") {
    return <Blocked message={preview.refusal.message} />;
  }
  const { plan } = preview;
  const rows: ReadonlyArray<readonly [CheckpointRestorePlanFile, string]> = [
    ...plan.created.map((file) => [file, tr("rollback.preview.kind.created")] as const),
    ...plan.modified.map((file) => [file, tr("rollback.preview.kind.modified")] as const),
    ...plan.deleted.map((file) => [file, tr("rollback.preview.kind.deleted")] as const),
  ].sort(([a], [b]) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  const conflicts = plan.dirtyConflicts ?? [];
  return (
    <>
      {stale ? (
        <p role="status" data-checkpoint-restore-stale="" className="text-xs text-foreground">
          {tr("rollback.preview.stale")}
        </p>
      ) : null}
      <div data-checkpoint-restore-preview="" className={flat ? "space-y-1.5 rounded-md bg-muted/50 px-2.5 py-2 text-xs text-foreground" : "space-y-1.5 rounded-md border border-border bg-muted/40 px-2.5 py-2 text-xs text-foreground"}>
        {rows.length === 0 ? (
          <p>{tr("rollback.preview.none")}</p>
        ) : (
          <>
            <div className="flex items-center justify-between gap-2">
              <span data-checkpoint-restore-summary="" className="font-medium tabular-nums">
                {tr("rollback.preview.summary", { created: plan.created.length, modified: plan.modified.length, deleted: plan.deleted.length })}
              </span>
              {plan.unifiedDiff.length > 0 ? (
                <button
                  type="button"
                  aria-expanded={showDiff}
                  aria-controls={DIFF_ID}
                  data-checkpoint-restore-diff-toggle=""
                  onClick={() => setShowDiff((value) => !value)}
                  className="cursor-pointer font-medium text-foreground underline underline-offset-2 hover:opacity-80"
                >
                  {showDiff ? tr("rollback.preview.hideDiff") : tr("rollback.preview.showDiff")}
                </button>
              ) : null}
            </div>
            <ul data-checkpoint-restore-files="" className="space-y-0.5 text-muted-foreground">
              {rows.slice(0, FILES_SHOWN).map(([file, kind]) => (
                <li key={file.path} className="flex min-w-0 items-center gap-2">
                  <span className="w-16 shrink-0">{kind}</span>
                  <span className="min-w-0 truncate font-mono">{file.path}</span>
                  {file.isBinary ? <span className="ml-auto shrink-0">{tr("rollback.preview.binary")}</span> : null}
                </li>
              ))}
              {rows.length > FILES_SHOWN ? <li>{tr("rollback.preview.more", { count: rows.length - FILES_SHOWN })}</li> : null}
            </ul>
          </>
        )}
        {conflicts.length > 0 ? (
          <p data-checkpoint-restore-conflicts="" className="font-medium">
            {conflicts.length === 1 ? tr("rollback.preview.conflictsSingular") : tr("rollback.preview.conflictsPlural", { count: conflicts.length })}
          </p>
        ) : null}
        {showDiff ? (
          <pre id={DIFF_ID} data-checkpoint-restore-diff="" className="max-h-56 overflow-auto rounded-md border border-border/60 bg-[var(--surface-code-well)] p-2 font-mono text-xs leading-snug text-foreground">
            {plan.unifiedDiff}
          </pre>
        ) : null}
        {showDiff && plan.unifiedDiffTruncated ? <p className="text-muted-foreground">{tr("rollback.preview.diffTruncated")}</p> : null}
      </div>
      {plan.restoreBlocked ? <Blocked message={plan.restoreBlocked.message} /> : null}
    </>
  );
}

function Blocked({ message }: { readonly message: string }) {
  return (
    <p role="alert" data-checkpoint-restore-blocked="" className="rounded-md border border-border bg-muted/50 px-2.5 py-1.5 text-xs text-foreground">
      {message}
    </p>
  );
}
