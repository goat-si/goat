import type { VcsRef } from "@goat2/contracts";
import * as Arr from "effect/Array";
import * as Result from "effect/Result";
/** New temporary branches use GOAT names; readers also recognize older clients' prefixes. */
export const WORKTREE_BRANCH_PREFIX = "goat";
export function deriveLocalBranchNameFromRemoteRef(branchName: string): string {
  const firstSeparatorIndex = branchName.indexOf("/");
  if (firstSeparatorIndex <= 0 || firstSeparatorIndex === branchName.length - 1) {
    return branchName;
  }
  return branchName.slice(firstSeparatorIndex + 1);
}

const stripGitSuffix = (path: string) => path.replace(/\.git$/i, "");

export function canonicalRepositoryPath(path: string): string {
  return path
    .split("/")
    .map((segment) => {
      try {
        return encodeURIComponent(decodeURIComponent(segment).toLowerCase()).toLowerCase();
      } catch {
        return segment.toLowerCase();
      }
    })
    .join("/");
}

function lowerCaseRemote(value: string, dropSuffix = stripGitSuffix): string {
  return dropSuffix(value.trim().replace(/\/+$/g, "")).toLowerCase();
}

/**
 * The host and repository path a remote names, lower case and without a port, or null for a
 * remote that names no host, such as a local path. Most hosts serve `name.git` as `name`, so the
 * path drops that suffix unless `keepGitSuffix` asks for the name as written.
 */
export function parseGitRemoteRepository(
  value: string,
  options?: { readonly keepGitSuffix?: boolean },
): { readonly host: string; readonly path: string } | null {
  const dropSuffix = options?.keepGitSuffix ? (path: string) => path : stripGitSuffix;
  const normalized = lowerCaseRemote(value, dropSuffix);

  if (/^(?:ssh|https?|git):\/\//i.test(normalized)) {
    try {
      // Apply suffix policy to the path: `.git` may sit before a query or fragment.
      const url = new URL(value.trim().toLowerCase());
      const repositorySegments = dropSuffix(url.pathname.replace(/\/+$/, ""))
        .split("/")
        .filter((segment) => segment.length > 0);
      if (url.hostname && repositorySegments.length > 1) {
        return { host: url.hostname, path: canonicalRepositoryPath(repositorySegments.join("/")) };
      }
    } catch {
      return null;
    }
  }

  // A userless one-letter prefix is a Windows drive, not an SCP host.
  const scpStyleHostAndPath = /^[a-z]:/i.test(normalized)
    ? null
    : /^(?:[a-zA-Z0-9._-]+@)?(\[[0-9a-f:.]+\]|[^@:/\\\s[\]]+):\/?([^/\s]+(?:\/[^/\s]+)+)$/i.exec(
        normalized,
      );
  const scpHost = scpStyleHostAndPath?.[1];
  const scpPath = scpStyleHostAndPath?.[2];
  if (!scpHost || !scpPath) return null;
  const path = canonicalRepositoryPath(scpPath);
  if (!scpHost.startsWith("[")) return { host: scpHost, path };
  try {
    // Spell an IPv6 host as the URL branch does, so `[::1]:a/b` and `ssh://[::1]/a/b` share a key.
    return { host: new URL(`ssh://${scpHost}`).hostname, path };
  } catch {
    return null;
  }
}

/**
 * `host/path` for a remote that names a host, otherwise the remote itself, lower case. A host that
 * spells repositories differently over SSH or treats `.git` literally has its source control registry's
 * `repositoryKeyFromRemote` rewrite this, so persisted keys come from that, not from here.
 */
export function normalizeGitRemoteUrl(value: string): string {
  const repository = parseGitRemoteRepository(value);
  if (repository !== null) return `${repository.host}/${repository.path}`;
  // The key is shown to clients and persisted, so a URL it cannot parse keeps only what names the
  // repository: no password, query or fragment, and a user only over SSH, where it is a login name.
  const remote = lowerCaseRemote(value);
  const url = /^([a-z][a-z0-9+.-]*):\/\/(?:([^/?#:@]*)(?::[^/?#]*)?@)?([^?#]*)/.exec(remote);
  if (url === null) return remote;
  const [, scheme = "", user = "", rest = ""] = url;
  return lowerCaseRemote(`${scheme}://${scheme === "ssh" && user ? `${user}@` : ""}${rest}`);
}

// Replace only Git-rejected whitespace; nonbreaking spaces are valid ref characters.
export function sanitizeNewRefName(rawName: string): string {
  return rawName.trim().replace(/[ \t\n\r\f\v]+/g, "-");
}

export function dedupeRemoteBranchesWithLocalMatches(
  refs: ReadonlyArray<VcsRef>,
): ReadonlyArray<VcsRef> {
  const localBranchNames = new Set(
    Arr.filterMap(refs, (refName) =>
      refName.isRemote ? Result.failVoid : Result.succeed(refName.name),
    ),
  );

  return refs.filter((refName) => {
    if (!refName.isRemote || refName.remoteName !== "origin") {
      return true;
    }

    const localBranchName = deriveLocalBranchNameFromRemoteRef(refName.name);
    return localBranchName.length === 0 || !localBranchNames.has(localBranchName);
  });
}

