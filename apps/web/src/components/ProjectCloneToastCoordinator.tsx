import { scopedProjectKey, scopeProjectRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import {
  type AtomCommandResult,
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "~/runtime-overrides/client-runtime/state/runtime.ts";
import {
  projectCloneDisplayName,
  projectCloneProgressSummary,
  type EnvironmentId,
  type ProjectCloneSnapshot,
  type ProjectId,
} from "@goat2/contracts";
import { useEffect, useRef } from "react";

import { useNewThreadHandler } from "../hooks/useHandleNewThread";
import { useEnvironments } from "../state/environments";
import {
  isProjectCloneToastSilenced,
  silenceProjectCloneToasts,
  useEnvironmentProjectClones,
  useProjectCloneToastHolds,
  useProjectCloneToastSilenceVersion,
} from "../state/projectClones";
import { sourceControlEnvironment } from "../state/sourceControl";
import { useAtomCommand } from "../state/use-atom-command";
import { toastManager } from "./ui/toast";
import { stackedThreadToast } from "./ui/toastHelpers";
import { formatCloneFailureMessage } from "../state/projectClones";

export function ProjectCloneToastCoordinator() {
  const { environments } = useEnvironments();
  return environments.map((environment) => (
    <EnvironmentCloneToasts
      key={environment.environmentId}
      environmentId={environment.environmentId}
    />
  ));
}

interface TrackedToast {
  readonly toastId: ReturnType<typeof toastManager.add>;
  readonly renderedKey: string;
  readonly phase: ProjectCloneSnapshot["phase"];
  readonly startedAt: ProjectCloneSnapshot["startedAt"];
  readonly closed?: true;
}

function renderKey(clone: ProjectCloneSnapshot): string {
  return `${clone.phase}:${clone.stage}:${clone.percent ?? ""}:${clone.detail ?? ""}:${clone.stalled === true}:${clone.error ?? ""}`;
}

async function runCloneAction(
  title: string,
  action: () => Promise<AtomCommandResult<unknown, unknown>>,
) {
  const result = await action();
  if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
    const error = squashAtomCommandFailure(result);
    toastManager.add(
      stackedThreadToast({
        type: "error",
        title,
        description: error instanceof Error ? error.message : "An error occurred.",
      }),
    );
  }
}

function EnvironmentCloneToasts({ environmentId }: { environmentId: EnvironmentId }) {
  const clones = useEnvironmentProjectClones(environmentId);
  // A clone handed back from a draft must toast now, not at its next snapshot.
  useProjectCloneToastSilenceVersion();
  const toastHolds = useProjectCloneToastHolds();
  const handleNewThread = useNewThreadHandler();
  const cancelClone = useAtomCommand(sourceControlEnvironment.cancelProjectClone, {
    reportFailure: false,
  });
  const retryClone = useAtomCommand(sourceControlEnvironment.retryProjectClone, {
    reportFailure: false,
  });
  const toasts = useRef(new Map<string, TrackedToast>());

  const openProject = (projectId: ProjectId) => {
    void handleNewThread(scopeProjectRef(environmentId, projectId));
  };

  // oxlint-disable-next-line goat/react-effect-budget -- synchronizes host clone snapshots with persistent toasts
  useEffect(() => {
    const seen = new Set<string>();
    for (const clone of clones) {
      seen.add(clone.cloneId);
      const key = renderKey(clone);
      const tracked = toasts.current.get(clone.cloneId);
      const sameAttempt = tracked?.startedAt === clone.startedAt;
      const name = projectCloneDisplayName(clone);
      const closeToast = () => {
        const current = toasts.current.get(clone.cloneId);
        if (!current) return;
        toastManager.close(current.toastId);
        toasts.current.delete(clone.cloneId);
      };
      const ref = { environmentId, projectId: clone.projectId };
      if (
        (isProjectCloneToastSilenced(ref) || toastHolds.has(scopedProjectKey(ref))) &&
        (clone.phase === "running" || clone.phase === "done")
      ) {
        closeToast();
        continue;
      }
      if (sameAttempt && tracked.renderedKey === key) continue;
      if (
        sameAttempt &&
        tracked.closed &&
        (tracked.phase !== "running" || clone.phase !== "failed")
      ) {
        continue;
      }

      const showToast = (options: ReturnType<typeof stackedThreadToast>) => {
        const rendered = { renderedKey: key, phase: clone.phase, startedAt: clone.startedAt };
        if (tracked && !tracked.closed) {
          toastManager.update(tracked.toastId, options);
          toasts.current.set(clone.cloneId, { toastId: tracked.toastId, ...rendered });
          return;
        }

        const toastId = toastManager.add({
          ...options,
          // Updates to a closing toast are ignored, even before it has been removed.
          onClose: () => {
            const current = toasts.current.get(clone.cloneId);
            if (current?.toastId === toastId) {
              toasts.current.set(clone.cloneId, { ...current, closed: true });
            }
          },
        });
        toasts.current.set(clone.cloneId, { toastId, ...rendered });
      };

      if (clone.phase === "running") {
        const options = stackedThreadToast({
          type: "loading",
          title: `Cloning ${name}`,
          description: projectCloneProgressSummary(clone),
          timeout: 0,
          actionProps: {
            children: "Cancel",
            onClick: () => {
              void runCloneAction("Failed to cancel clone", () =>
                cancelClone({ environmentId, input: { projectId: clone.projectId } }),
              );
            },
          },
          data: { hideCopyButton: true },
        });
        showToast(options);
        continue;
      }

      if (clone.phase === "done") {
        const options = stackedThreadToast({
          type: "success",
          title: `Cloned ${name}`,
          description: clone.destinationPath,
          timeout: 8_000,
          actionProps: {
            children: "Open project",
            onClick: () => {
              closeToast();
              openProject(clone.projectId);
            },
          },
          data: { hideCopyButton: true },
        });
        showToast(options);
        continue;
      }

      const cancelled = clone.phase === "cancelled";
      const options = stackedThreadToast({
        type: cancelled ? "info" : "error",
        title: cancelled ? `Cancelled cloning ${name}` : `Failed to clone ${name}`,
        description: cancelled ? clone.destinationPath : formatCloneFailureMessage(clone.errorReason, clone.error),
        timeout: 0,
        actionProps: {
          children: "Retry",
          onClick: () => {
            void runCloneAction("Failed to retry clone", () =>
              retryClone({ environmentId, input: { projectId: clone.projectId } }),
            );
          },
        },
        data: { hideCopyButton: true },
      });
      showToast(options);
    }

    for (const [projectId, tracked] of toasts.current) {
      if (seen.has(projectId)) continue;
      if (tracked.phase !== "done") toastManager.close(tracked.toastId);
      toasts.current.delete(projectId);
    }
  }, [
    cancelClone,
    clones,
    environmentId,
    openProject,
    retryClone,
    toastHolds,
  ]);

  // oxlint-disable-next-line goat/react-effect-budget -- closes persistent toasts when the coordinator unmounts
  useEffect(
    () => () => {
      for (const tracked of toasts.current.values()) toastManager.close(tracked.toastId);
      toasts.current.clear();
    },
    [],
  );

  return null;
}
