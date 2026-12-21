// GOAT 2: the phone shell's side of folder placement (the rules live in @goat2/contracts-rs folderPlacement.ts).
import type { RepositoryIdentity } from "@goat2/contracts";

export {
  GOAT2_NO_PROJECT_ROOT,
  GOAT2_NO_PROJECT_TITLE,
  cardFolderOf,
  folderPlacementOf,
  folderTitleOf,
  projectFolderLabel,
  projectDisplayTitle,
  projectHoldingCard,
  stripManagedBareRepoSuffix,
  trimFolder,
  type FolderPlacement,
  type FolderPlacementCard,
} from "@goat2/contracts-rs";

/**
 * A stand-in v1 repository identity from a card's repository key (a normalized remote such as `github.com/owner/repo`,
 * never a URL with credentials), so GOAT 1's grouping (repositoryGroupingKeyOf) merges the checkouts of one repository.
 * The locator repeats the key: the host never serves the remote URL.
 */
export function standInRepositoryIdentity(
  repositoryKey: string | null | undefined,
  rootPath?: string,
): RepositoryIdentity | null {
  const key = repositoryKey?.trim();
  if (!key || key.includes("\0")) return null;
  const segments = key.split("/").filter(Boolean);
  const path = segments.length > 1 ? segments.slice(1).join("/") : key;
  const name = segments.at(-1);
  return {
    canonicalKey: key,
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: key },
    displayName: path,
    ...(name ? { name } : {}),
    ...(rootPath ? { rootPath } : {}),
  } as RepositoryIdentity;
}
