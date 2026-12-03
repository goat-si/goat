import {
  describeThreadWorkspaceRecovery,
  describeThreadWorkspaceRestore,
  ThreadId,
  type ScopedThreadRef,
  type ThreadWorkspaceStatus,
} from "@goat/contracts";
import { squashAtomCommandFailure } from "@goat/client-runtime/state/runtime";
import { useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../../../host/HostProvider";
import { threadWorkspaceNeedsAttention } from "../../components/chat/ThreadWorkspaceBanner";
import { useThreadWorkspaceStatus } from "../../components/chat/useThreadWorkspaceStatus";
import { ComposerBanner } from "../../components/chat/ComposerBanner";
import { Button } from "../../components/ui/button";
import { toastManager } from "../../components/ui/toast";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { V1Boundary } from "../V1Boundary";

const NO_SUBSCRIBE = () => () => {};

/** Honest GOAT 2 recovery copy: sending a message does not auto-recreate a missing worktree. */
export function describeGoat2WorkspaceRecovery(
  status: Pick<ThreadWorkspaceStatus, "worktreePath" | "branch" | "recreatable"> & {
    readonly state: "missing" | "cleaned";
  },
): { readonly body: string; readonly inPlace: boolean } {
  const base = describeThreadWorkspaceRecovery(status);
  if (!base.inPlace) return base;
  return {
    body:
      status.state === "cleaned"
        ? "Restore brings back its files from the snapshot taken before cleanup, or start in a new worktree."
        : `Recreate rebuilds it from ${status.branch ?? "its branch"}, or start in a new worktree.`,
    inPlace: true,
  };
}

function Goat2ThreadWorkspaceBanner({
  threadRef,
  status,
  refresh,
}: {
  threadRef: ScopedThreadRef;
  status: ThreadWorkspaceStatus;
  refresh: () => void;
}) {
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
              : "Could not restore the worktree.",
        );
      },
      () => failed("Could not restore the worktree."),
    );
  };
  const recovery =
    status.state === "cleaned" || status.state === "missing"
      ? describeGoat2WorkspaceRecovery({ ...status, state: status.state })
      : null;
  const [title, body] =
    setupOnly || recovery === null
      ? [
          "This worktree was recreated, but its setup did not finish.",
          "Run setup now to finish preparing this worktree.",
        ]
      : status.state === "cleaned"
        ? ["This thread's worktree was cleaned up to save space.", recovery.body]
        : ["This thread's worktree folder is missing.", recovery.body];
  const primary = setupOnly
    ? pending === "restore"
      ? "Running setup…"
      : "Run setup now"
    : pending === "restore"
      ? "Restoring…"
      : status.state === "cleaned"
        ? "Restore"
        : "Recreate";
  return (
    <div className="flex flex-wrap items-center gap-2 p-2">
      <div className="min-w-0 flex-1">
        <div>{title}</div>
        <div>{body}</div>
        {error && (
          <div role="alert">
            {error} Start in a new worktree to keep working; the branch and any snapshot stay.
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
          {pending === "fresh" ? "Starting…" : "Start in a new worktree"}
        </Button>
      )}
    </div>
  );
}

function WorkspaceRestoreBannerInner({ threadId, worktreePath, runKey }: { threadId: string; worktreePath: string; runKey: string }) {
  const client = useOptionalHostClient();
  const connection = useSyncExternalStore(
    client?.subscribe ?? NO_SUBSCRIBE,
    () => client?.getSnapshot().connection ?? "open",
    () => "open",
  );
  const threadRef = { environmentId: GOAT2_ENVIRONMENT_ID, threadId: ThreadId.make(threadId) };
  const effectiveRunKey = client ? `${connection}:${runKey}` : runKey;
  const query = useThreadWorkspaceStatus(threadRef, worktreePath, true, effectiveRunKey);
  const status = query.data;
  if (!status || !threadWorkspaceNeedsAttention(status)) return null;
  return (
    <V1Boundary data-status-banner="workspace">
      <ComposerBanner.Root density="comfortable" placement="floating" variant={status.state === "present" ? "info" : "warning"}>
        <Goat2ThreadWorkspaceBanner key={threadId} threadRef={threadRef} status={status} refresh={query.refresh} />
      </ComposerBanner.Root>
    </V1Boundary>
  );
}

export function WorkspaceRestoreBanner(props: { threadId: string; worktreePath: string; runKey: string }) {
  return (
    <AppAtomRegistryProvider>
      <WorkspaceRestoreBannerInner {...props} />
    </AppAtomRegistryProvider>
  );
}
