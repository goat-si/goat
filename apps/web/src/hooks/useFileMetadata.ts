import { AuthFilesystemReadScope, type EnvironmentId, type ScopedThreadRef } from "@goat/contracts";
import { resolvePathLinkTarget, splitFilePathPosition } from "@goat/shared/fileLinks";
import {
  isAbsolutePath,
  isNetworkPath,
  isWindowsAbsolutePath,
  normalizeProjectPathForComparison,
} from "@goat/shared/path";
import { useContext } from "react";

import { useEnvironmentScope } from "../state/session";
import { projectEnvironment } from "../state/projects";
import { useEnvironmentQuery } from "../state/query";
import { FileMetadataThreadContext } from "./FileMetadataThreadProvider";

function joinPosixPath(base: string, next: string): string {
  return `${base.replace(/\/+$/, "")}/${next.replace(/^\/+/, "")}`;
}

export function getFileMetadataQueryAtom(
  environmentId: EnvironmentId,
  path: string,
  cwd?: string,
  threadRef?: ScopedThreadRef | null,
  literal = false,
) {
  const hostPath = literal ? path : splitFilePathPosition(path).path;
  const targetPath = normalizeProjectPathForComparison(
    hostPath.startsWith("~/") || !cwd
      ? hostPath
      : // A POSIX name may end in `:<digits>`; Windows names cannot contain `:`.
        literal && !isWindowsAbsolutePath(cwd)
        ? isAbsolutePath(hostPath)
          ? hostPath
          : joinPosixPath(cwd, hostPath.replace(/^(?:\.\/)+/, ""))
        : resolvePathLinkTarget(hostPath, cwd),
  );
  const absolute = isAbsolutePath(targetPath) || targetPath.startsWith("~/");
  return (
    // Servers stat what they are asked about, and a network path leaks the
    // Windows user's NTLM credentials to its host before any chip is clicked.
    absolute && !isNetworkPath(targetPath) && targetPath.length <= 512
      ? projectEnvironment.fileMetadata({
          environmentId,
          input: {
            path: targetPath,
            ...(threadRef?.environmentId === environmentId ? { threadId: threadRef.threadId } : {}),
          },
        })
      : null
  );
}

export function useFileMetadata(
  environmentId: EnvironmentId | null | undefined,
  path: string,
  cwd?: string,
) {
  const canRead = useEnvironmentScope(environmentId ?? null, AuthFilesystemReadScope);
  const threadRef = useContext(FileMetadataThreadContext);
  return useEnvironmentQuery(
    environmentId && canRead
      ? getFileMetadataQueryAtom(environmentId, path, cwd, threadRef, true)
      : null,
  ).data;
}
