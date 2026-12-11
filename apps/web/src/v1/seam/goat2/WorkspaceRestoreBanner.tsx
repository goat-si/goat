import { RefreshCwIcon } from "../../components/solar";
import { HostErrorText } from "../../../i18n/HostErrorText";
import { useWebT, webT } from "../../../i18n/index.ts";
import {
  describeThreadWorkspaceRecovery,
  ThreadId,
  type ScopedThreadRef,
  type ThreadWorkspaceStatus,
  type ThreadWorkspaceRestoreResult,
} from "@goat2/contracts";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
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
  if (!base.inPlace) {
    const path = status.worktreePath;
    const key = status.state === "cleaned"
      ? path === null ? "details.cannotRestoreNoPath" : "details.cannotRestorePath"
      : path === null ? "details.cannotRecreateNoPath" : "details.cannotRecreatePath";
    return { body: webT(key, path === null ? undefined : { path }), inPlace: false };
  }
  return {
    body:
      status.state === "cleaned"
        ? webT("details.recoveryCleaned")
        : webT("details.recoveryMissing", { branch: status.branch ?? webT("details.recoveryBranch") }),
    inPlace: true,
  };
}

function describeWorkspaceRestore(result: ThreadWorkspaceRestoreResult, previousBranch: string | null) {
  const branch = result.branch;
  const previous = previousBranch ?? branch;
  let summary: string;
  let lost: string | null;
  switch (result.restoredFrom) {
    case "present":
      summary = webT("details.restoredPresent"); lost = null; break;
    case "snapshot":
      summary = webT("details.restoredSnapshot", { branch }); lost = webT("details.lostSnapshot"); break;
    case "branch":
      summary = webT("details.restoredBranch", { branch }); lost = webT("details.lostBranch"); break;
    case "remote-branch":
      summary = webT("details.restoredRemote", { branch }); lost = webT("details.lostRemote"); break;
    case "base":
      summary = webT("details.restoredBase", { branch }); lost = webT("details.lostBase"); break;
    case "fresh":
      if (result.startedFrom === "branch" || result.startedFrom === "remote-branch") {
        summary = webT(result.startedFrom === "branch" ? "details.restoredFreshBranch" : "details.restoredFreshRemote", { branch, previous });
        lost = webT("details.lostBranch");
      } else {
        summary = webT("details.restoredFreshBase", { branch });
        lost = webT("details.lostFreshBase", { previous });
      }
      break;
  }
  if (result.setupScript === "started") summary = [summary, webT("details.setupStarted")].join(" ");
  return { summary, lost };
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
          const { summary, lost } = describeWorkspaceRestore(result.value, status.branch);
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
      ? describeGoat2WorkspaceRecovery({ ...status, state: status.state })
      : null;
  const [title, body] =
    setupOnly || recovery === null
      ? [
          t("details.setupUnfinished"),
          t("details.setupHint"),
        ]
      : status.state === "cleaned"
        ? [t("details.cleaned"), recovery.body]
        : [t("details.missing"), recovery.body];
  const primary = setupOnly
    ? pending === "restore"
      ? t("details.setupRunning")
      : t("details.setupNow")
    : pending === "restore"
      ? t("sidebar.deleted.restoring")
      : status.state === "cleaned"
        ? t("sidebar.deleted.restore")
        : t("details.recreate");
  return (
    <div className="flex flex-wrap items-center gap-2 p-2">
      {/* A real basis: in a narrow column the actions wrap below instead of squeezing the explanation to a few
          characters per line. */}
      <div className="min-w-0 shrink grow basis-64">
        <div className="flex items-start gap-2"><RefreshCwIcon aria-hidden="true" className="size-4 shrink-0" />{title}</div>
        <div>{body}</div>
        {error && (
          <div role="alert">
            <HostErrorText message={error} /> {t("details.startFreshHint")}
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
          {t(pending === "fresh" ? "botHome.peekStarting" : "details.startFresh")}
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
      <ComposerBanner.Root density="comfortable" placement="floating" variant="info">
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
