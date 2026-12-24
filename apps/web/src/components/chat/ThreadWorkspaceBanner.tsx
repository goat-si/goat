import {
  describeThreadWorkspaceRecovery,
  describeThreadWorkspaceRestore,
  type ScopedThreadRef,
  type ThreadWorkspaceStatus,
} from "@goat2/contracts";
import { squashAtomCommandFailure } from "~/lib/atomCommands.ts";
import { useState } from "react";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import "../../i18n/groups/threadView.ts";
import { useWebT } from "../../i18n/index.ts";

/** A thread's worktree that is gone, cleaned up, or back without its setup, and the ways forward. */
export function threadWorkspaceNeedsAttention(status: ThreadWorkspaceStatus | null | undefined) {
  return (
    status != null &&
    (status.state === "cleaned" || status.state === "missing" || status.setupIncomplete === true)
  );
}

export function ThreadWorkspaceBanner({
  threadRef,
  status,
  refresh,
}: {
  threadRef: ScopedThreadRef;
  status: ThreadWorkspaceStatus;
  refresh: () => void;
}) {
  const t = useWebT();
  const restore = useAtomCommand(serverEnvironment.restoreThreadWorkspace, {
    reportFailure: false,
  });
  const [pending, setPending] = useState<"restore" | "fresh" | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (!threadWorkspaceNeedsAttention(status)) return null;
  const setupOnly = status.state === "present";
  const failed = (detail: string) => {
    setPending(null);
    setError(detail);
  };
  const run = (mode: "restore" | "fresh") => {
    setPending(mode);
    setError(null);
    restore({
      environmentId: threadRef.environmentId,
      input: { threadId: threadRef.threadId, mode },
    }).then(
      (result) => {
        if (result._tag === "Success") {
          setPending(null);
          const { summary, lost } = describeThreadWorkspaceRestore({
            ...result.value,
            ...(status.branch === null ? {} : { previousBranch: status.branch }),
          });
          toastManager.add({
            type: "success",
            title: summary,
            ...(lost === null ? {} : { description: lost }),
          });
          refresh();
          return;
        }
        const failure = squashAtomCommandFailure(result);
        failed(
          typeof failure === "object" &&
            failure !== null &&
            "detail" in failure &&
            typeof failure.detail === "string"
            ? failure.detail
            : failure instanceof Error
              ? failure.message
              : t("details.restoreFailed"),
        );
      },
      () => failed(t("details.restoreFailed")),
    );
  };
  const recovery =
    status.state === "cleaned" || status.state === "missing"
      ? describeThreadWorkspaceRecovery({ ...status, state: status.state })
      : null;
  const [title, body] =
    setupOnly || recovery === null
      ? [
          t("details.setupUnfinished"),
          t("threadView.setupAgain"),
        ]
      : status.state === "cleaned"
        ? [t("details.cleaned"), recovery.body]
        : [t("details.missing"), recovery.body];
  const primary = setupOnly
    ? pending === "restore"
      ? t("details.setupRunning")
      : t("details.setupNow")
    : pending === "restore"
      ? t("rollback.dialog.restoring")
      : status.state === "cleaned"
        ? t("sidebar.deleted.restore")
        : t("details.recreate");
  return (
    <div className="flex flex-wrap items-center gap-2 p-2">
      <div className="min-w-0 flex-1">
        <div>{title}</div>
        <div>{body}</div>
        {error && (
          <div role="alert">
            {error} {t("details.startFreshHint")}
          </div>
        )}
      </div>
      {(recovery === null || recovery.inPlace) && (
        <Button
          size="xs"
          variant="ghost"
          disabled={pending !== null}
          onClick={() => run("restore")}
        >
          {primary}
        </Button>
      )}
      {!setupOnly && (
        <Button size="xs" variant="ghost" disabled={pending !== null} onClick={() => run("fresh")}>
          {pending === "fresh" ? t("botHome.peekStarting") : t("details.startFresh")}
        </Button>
      )}
    </div>
  );
}
