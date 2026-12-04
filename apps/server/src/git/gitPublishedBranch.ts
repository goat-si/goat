// A branch remote of "." tracks another local branch, which no change request can have as its head.
export function publishedRemoteName(branchRemote: string | null): string | null {
  return branchRemote === "." ? null : branchRemote;
}

export function resolveSavedUpstream(
  savedRemoteName: string,
  savedRemoteRef: string,
): { readonly remoteName: string | null; readonly upstreamRef: string | null } {
  const remoteName = publishedRemoteName(savedRemoteName);
  return {
    remoteName,
    upstreamRef:
      remoteName === null ? null : `${remoteName}/${savedRemoteRef.replace(/^refs\/heads\//, "")}`,
  };
}

export function appendUnique(values: string[], next: string | null | undefined): void {
  const trimmed = next?.trim() ?? "";
  if (trimmed.length === 0 || values.includes(trimmed)) {
    return;
  }
  values.push(trimmed);
}
