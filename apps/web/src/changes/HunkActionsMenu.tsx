// GOAT 2 (diff hunk actions): per-hunk Stage / Unstage / Revert for an edited file in the Changes panel's Uncommitted,
// Unstaged and Staged scopes, opened from the file's sticky header. Revert asks for a second click, and every action
// offers Undo right after it lands (the host applies the same patch the other way). Host: `git_apply_patch`, which
// runs `git apply --check` first so a hunk that changed since the diff was read changes nothing.
import { useRef, useState, type MouseEvent } from "react";
import type { FileDiffMetadata } from "@pierre/diffs";
import { undoHunkAction, type HunkPatchAction } from "@goat2/client/hunk-patch";
import { useClient } from "../host/HostProvider.tsx";
import type { CommandResult } from "../host/wire.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { LayersIcon } from "../components/solar";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { toastManager } from "../components/ui/toast";
import { resolveFileDiffPath } from "../lib/diffRendering";
import { fileHunkActions, hunkPatchFromFileDiff } from "./hunkActions.ts";

const ACTION_LABEL: Readonly<Record<HunkPatchAction, WebTranslationKey>> = {
  stage: "changes.hunks.stage",
  unstage: "changes.hunks.unstage",
  revert: "changes.hunks.revert",
  reapply: "changes.hunks.reapply",
};
const DONE_LABEL: Readonly<Record<HunkPatchAction, WebTranslationKey>> = {
  stage: "changes.hunks.staged",
  unstage: "changes.hunks.unstaged",
  revert: "changes.hunks.reverted",
  reapply: "changes.hunks.reapplied",
};

const quietButton =
  "inline-flex h-6 cursor-pointer items-center rounded-md px-2 text-xs text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-45";
const solidButton =
  "inline-flex h-6 cursor-pointer items-center rounded-md border border-border bg-background px-2 text-xs font-medium text-foreground transition-colors hover:bg-muted/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-45";

export interface HunkActionsMenuProps {
  readonly fileDiff: FileDiffMetadata;
  /** The Changes scope shown (`uncommitted`, `unstaged`, `staged`, ...); other scopes get no menu. */
  readonly scope: string | null;
  /** The thread key the panel shows (a remote thread's key routes the command to its machine). */
  readonly threadId: string;
  readonly cwd: string;
  /** False while whitespace changes are hidden: a hunk patch must match the file exactly. */
  readonly exact: boolean;
  readonly onShowWhitespace: () => void;
  /** Re-read the diff after the index or working tree changed. */
  readonly onApplied: () => void;
}

function hunkHeading(fileDiff: FileDiffMetadata, index: number): string {
  const hunk = fileDiff.hunks[index];
  if (!hunk) return "";
  const range = `@@ -${hunk.deletionStart},${hunk.deletionCount} +${hunk.additionStart},${hunk.additionCount} @@`;
  return hunk.hunkContext ? `${range} ${hunk.hunkContext}` : range;
}

function createHunkUndoHandler(args: {
  readonly client: ReturnType<typeof useClient>;
  readonly cwd: string;
  readonly threadId: string;
  readonly action: HunkPatchAction;
  readonly patch: string;
  readonly onApplied: () => void;
  readonly failedTitle: string;
  readonly staleMessage: string;
  readonly fallbackMessage: string;
  readonly onBusyChange?: (busy: boolean) => void;
}): () => void {
  let running = false;
  let settled = false;
  return () => {
    if (running || settled) return;
    running = true;
    args.onBusyChange?.(true);
    void args.client
      .gitApplyPatch({
        cwd: args.cwd,
        threadId: args.threadId,
        patch: args.patch,
        action: undoHunkAction(args.action),
      })
      .catch(
        (cause: unknown) =>
          ({ ok: false, error: { message: cause instanceof Error ? cause.message : String(cause) } }) as CommandResult,
      )
      .then((result) => {
        running = false;
        args.onBusyChange?.(false);
        if (result.ok) {
          settled = true;
          args.onApplied();
        } else {
          const description =
            result.error?.reason === "patch_does_not_apply"
              ? args.staleMessage
              : (result.error?.message ?? args.fallbackMessage);
          toastManager.add({ type: "error", title: args.failedTitle, description });
        }
      });
  };
}

export function HunkActionsMenu({
  fileDiff,
  scope,
  threadId,
  cwd,
  exact,
  onShowWhitespace,
  onApplied,
}: HunkActionsMenuProps) {
  const client = useClient();
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [confirmingRevert, setConfirmingRevert] = useState<number | null>(null);
  // The hunk row being applied, or "undo" while a toast's Undo runs. `inFlight` is the same fact
  // read synchronously: the toast keeps the Undo handler of the render that showed it.
  const [busy, setBusy] = useState<number | "undo" | null>(null);
  const inFlight = useRef(false);
  const mountedRef = useRef(true);
  const [error, setError] = useState<string | null>(null);
  const actions = fileHunkActions(fileDiff, scope);
  if (actions.length === 0) return null;
  const path = resolveFileDiffPath(fileDiff);
  const count = fileDiff.hunks.length;

  const send = (action: HunkPatchAction, patch: string): Promise<CommandResult> =>
    client.gitApplyPatch({ cwd, threadId, patch, action }).catch(
      (cause: unknown) =>
        ({ ok: false, error: { message: cause instanceof Error ? cause.message : String(cause) } }) as CommandResult,
    );

  const failureText = (result: CommandResult) =>
    result.error?.reason === "patch_does_not_apply"
      ? t("changes.hunks.stale")
      : (result.error?.message ?? t("changes.hunks.failed"));

  const run = async (index: number, action: HunkPatchAction) => {
    const patch = hunkPatchFromFileDiff(fileDiff, index);
    if (!patch || inFlight.current) return;
    inFlight.current = true;
    setBusy(index);
    setError(null);
    const result = await send(action, patch);
    inFlight.current = false;
    if (mountedRef.current) {
      setBusy(null);
      setConfirmingRevert(null);
    }
    if (!result.ok) {
      if (mountedRef.current) setError(failureText(result));
      return;
    }
    if (mountedRef.current) setOpen(false);
    onApplied();
    const handleUndo = createHunkUndoHandler({
      client,
      cwd,
      threadId,
      action,
      patch,
      onApplied,
      failedTitle: t("changes.hunks.failed"),
      staleMessage: t("changes.hunks.stale"),
      fallbackMessage: t("changes.hunks.failed"),
      onBusyChange: (active) => {
        if (!mountedRef.current) return;
        inFlight.current = active;
        setBusy(active ? "undo" : null);
      },
    });
    toastManager.add({
      type: "success",
      title: t(DONE_LABEL[action]),
      description: path,
      actionProps: { children: t("changes.hunks.undo"), onClick: handleUndo },
    });
  };

  // The header row toggles the file when clicked; the menu's own clicks stay in the menu.
  const keepInside = (event: MouseEvent) => event.stopPropagation();

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (!next) {
          setConfirmingRevert(null);
          setError(null);
        }
      }}
    >
      <PopoverTrigger
        render={
          <button
            ref={(node) => {
              mountedRef.current = node !== null;
            }}
            type="button"
            data-hunk-actions-trigger=""
            aria-label={t("changes.hunks.menuLabel", { file: path })}
            onClick={keepInside}
            className="ml-1.5 inline-flex h-5 cursor-pointer items-center gap-1 rounded-md px-1.5 text-2xs text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          />
        }
      >
        <LayersIcon className="size-3 shrink-0" aria-hidden="true" />
        <span className="tabular-nums">
          {t(count === 1 ? "changes.hunks.countOne" : "changes.hunks.countOther", { count })}
        </span>
      </PopoverTrigger>
      <PopoverPopup align="end" side="bottom" width="md" data-hunk-actions-popup="" onClick={keepInside}>
        <div className="flex max-h-80 flex-col gap-1 overflow-auto text-xs">
          {!exact ? (
            <div data-hunk-actions-whitespace="" className="flex flex-col gap-2 p-1">
              <p className="text-muted-foreground">{t("changes.hunks.whitespaceHidden")}</p>
              <button
                type="button"
                className={solidButton}
                onClick={() => {
                  onShowWhitespace();
                }}
              >
                {t("changes.hunks.showWhitespace")}
              </button>
            </div>
          ) : (
            fileDiff.hunks.map((hunk, index) => (
              <div
                key={`${hunk.deletionStart}:${hunk.additionStart}:${index}`}
                data-hunk-actions-row={index}
                className="flex items-center justify-between gap-2 rounded-md px-1 py-1 hover:bg-muted/40"
              >
                <div className="flex min-w-0 flex-col">
                  <span className="truncate font-mono text-2xs text-muted-foreground">{hunkHeading(fileDiff, index)}</span>
                  <span className="text-2xs tabular-nums text-muted-foreground">
                    +{hunk.additionLines} -{hunk.deletionLines}
                  </span>
                </div>
                <div className="flex shrink-0 items-center gap-1">
                  {confirmingRevert === index ? (
                    <>
                      <button type="button" className={quietButton} onClick={() => setConfirmingRevert(null)}>
                        {t("changes.hunks.cancel")}
                      </button>
                      <button
                        type="button"
                        data-hunk-actions-confirm-revert=""
                        disabled={busy !== null}
                        className={solidButton}
                        onClick={() => void run(index, "revert")}
                      >
                        {t("changes.hunks.confirmRevert")}
                      </button>
                    </>
                  ) : (
                    actions.map((action) => (
                      <button
                        key={action}
                        type="button"
                        data-hunk-action={action}
                        disabled={busy !== null}
                        className={action === "revert" ? quietButton : solidButton}
                        onClick={() => (action === "revert" ? setConfirmingRevert(index) : void run(index, action))}
                      >
                        {t(ACTION_LABEL[action])}
                      </button>
                    ))
                  )}
                </div>
              </div>
            ))
          )}
          {confirmingRevert !== null ? (
            <p className="px-1 text-2xs text-muted-foreground">{t("changes.hunks.revertWarning")}</p>
          ) : null}
          {error ? (
            <p role="alert" data-hunk-actions-error="" className="px-1 text-2xs text-foreground">
              {error}
            </p>
          ) : null}
        </div>
      </PopoverPopup>
    </Popover>
  );
}
