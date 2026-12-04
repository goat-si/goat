import { useTimelineThreadId } from "~/state/queries";
import { squashAtomCommandFailure } from "@goat/client-runtime/state/runtime";
import { AuthFilesystemWriteScope, type EnvironmentId, type ScopedThreadRef } from "@goat/contracts";
import { createRef, useEffect, useState, useSyncExternalStore } from "react";

import { projectEnvironment } from "~/state/projects";
import { readEnvironmentScope, useEnvironmentScope } from "~/state/session";
import { useAtomCommand } from "~/state/use-atom-command";

import type { FileSaveCoordinator } from "./fileSaveCoordinator";
import {
  confirmProjectFileQueryData,
  getProjectFileSaveSession,
  getUnsavedProjectFileQueryData,
  getProjectFileData,
  reloadProjectFileData,
} from "./projectFilesQueryState";

const FILE_SAVE_DEBOUNCE_MS = 500;

interface FileSaveOptions {
  environmentId: EnvironmentId;
  threadRef: ScopedThreadRef;
  cwd: string;
  relativePath: string;
  onPendingChange: (relativePath: string, pending: boolean) => void;
}

export function useFileSaveCoordinator({
  environmentId,
  threadRef,
  cwd,
  relativePath,
  onPendingChange,
}: FileSaveOptions) {
  const threadId = useTimelineThreadId();
  const fileSession = getProjectFileSaveSession(environmentId, cwd, relativePath, threadId);
  const status = useSyncExternalStore(fileSession.subscribe, fileSession.getStatus);
  const canWriteFiles = useEnvironmentScope(environmentId, AuthFilesystemWriteScope);
  const writeFile = useProjectFileWriter();
  // Pin the binding seen when this editor mounted, including when recovering a dirty draft.
  fileSession.pinBinding(getProjectFileData(environmentId, cwd, relativePath, threadId)?.workspaceBindingToken);
  const inputs = { environmentId, threadId, threadRef, cwd, relativePath, onPendingChange, writeFile, fileSession };
  const [current, setCurrent] = useState(() => ({
    inputs,
    session: createFileSaveSession(inputs),
  }));
  if (
    current.inputs.environmentId !== environmentId ||
    current.inputs.threadId !== threadId ||
    current.inputs.threadRef.threadId !== threadRef.threadId ||
    current.inputs.threadRef.environmentId !== threadRef.environmentId ||
    current.inputs.cwd !== cwd ||
    current.inputs.relativePath !== relativePath ||
    current.inputs.onPendingChange !== onPendingChange ||
    current.inputs.writeFile !== writeFile ||
    current.inputs.fileSession !== fileSession
  ) {
    setCurrent({ inputs, session: createFileSaveSession(inputs) });
  }
  const session = current.session;

  // Each surface leases the file's coordinator; retired callbacks stay inert.
  useEffect(session.setup, [session]);
  useEffect(() => {
    if (!canWriteFiles) return;
    let cancelled = false;
    // StrictMode cleanup cancels recovery from the retired surface lease.
    queueMicrotask(() => {
      if (cancelled) return;
      const unsaved = getUnsavedProjectFileQueryData(environmentId, cwd, relativePath, threadId);
      if (unsaved) session.recover(unsaved.contents);
    });
    return () => {
      cancelled = true;
    };
  }, [canWriteFiles, cwd, environmentId, relativePath, session, threadId]);
  return { ...session, status, canWriteFiles };
}

function useProjectFileWriter() {
  return useAtomCommand(projectEnvironment.writeFile);
}

function createFileSaveSession({
  environmentId,
  threadId,
  threadRef,
  cwd,
  relativePath,
  onPendingChange,
  writeFile,
  fileSession,
}: FileSaveOptions & {
  threadId: string | null | undefined;
  fileSession: ReturnType<typeof getProjectFileSaveSession>;
  writeFile: ReturnType<typeof useProjectFileWriter>;
}) {
  const coordinatorRef = createRef<FileSaveCoordinator>();
  const persistence = { confirmed: true };
  const setStatus = (next: Parameters<typeof fileSession.setStatus>[0]) =>
    fileSession.setStatus(next);
  return {
    retry: () => coordinatorRef.current?.retry(),
    overwrite: () => {
      if (!fileSession.requestOverwrite()) return;
      coordinatorRef.current?.retry();
    },
    reload: async () => {
      if (!fileSession.blocked) return;
      const bindingFailure = fileSession.status === "bindingInvalid" || fileSession.status === "bindingReloadFailed";
      setStatus("reloading");
      const result = await fileSession.enqueue(() =>
        reloadProjectFileData(environmentId, cwd, relativePath, threadId),
      );
      if (result._tag === "Success") fileSession.workspaceBindingToken = result.value.workspaceBindingToken;
      else setStatus(bindingFailure ? "bindingReloadFailed" : "reloadFailed");
    },
    change: (contents: string) => coordinatorRef.current?.change(contents),
    recover: (contents: string) => {
      const coordinator = coordinatorRef.current;
      if (!coordinator) return;
      if (coordinator.unconfirmedContents === null) coordinator.change(contents);
      else coordinator.retry();
    },
    setup: () => {
      const lease = fileSession.acquire(
        {
          debounceMs: FILE_SAVE_DEBOUNCE_MS,
          canPersist: () =>
            !fileSession.blocked && readEnvironmentScope(environmentId, AuthFilesystemWriteScope),
          persist: (nextContents) => {
            const generation = fileSession.generation;
            return fileSession.enqueue(async () => {
              if (
                generation !== fileSession.generation ||
                fileSession.blocked ||
                !readEnvironmentScope(environmentId, AuthFilesystemWriteScope)
              )
                return null;
              const baseline = getProjectFileData(environmentId, cwd, relativePath, threadId);
              const expectedVersion = fileSession.takeOverwrite() ? undefined : baseline?.version;
              setStatus("saving");
              const result = await writeFile({
                environmentId,
                input: {
                  threadId: threadRef.threadId,
                  cwd,
                  relativePath,
                  contents: nextContents,
                  ...(fileSession.workspaceBindingToken ? { workspaceBindingToken: fileSession.workspaceBindingToken } : {}),
                  ...(expectedVersion !== undefined ? { expectedVersion } : {}),
                  ...(baseline?.textFormat ? { textFormat: baseline.textFormat } : {}),
                },
              });
              if (result._tag === "Success") {
                // Advance the baseline before a serialized follow-up, including
                // when newer edits prevent this write from clearing the draft.
                persistence.confirmed =
                  confirmProjectFileQueryData(
                    environmentId,
                    cwd,
                    relativePath,
                    nextContents,
                    result.value,
                    threadId,
                  ) !== false;
                if (!persistence.confirmed) setStatus("unsaved");
              } else {
                const failure = squashAtomCommandFailure(result);
                const kind =
                  failure && typeof failure === "object" && "failure" in failure
                    ? failure.failure
                    : undefined;
                setStatus(
                  kind === "workspace_binding_invalid"
                    ? "bindingInvalid"
                    : kind === "changed_on_disk"
                    ? "changed"
                    : kind === "deleted_on_disk"
                      ? "deleted"
                      : "failed",
                );
              }
              return result;
            });
          },
          onConfirmed: () => persistence.confirmed,
        },
        (pending) => {
          onPendingChange(relativePath, pending);
        },
      );
      coordinatorRef.current = lease.coordinator;
      return () => {
        coordinatorRef.current = null;
        lease.release();
      };
    },
  };
}
