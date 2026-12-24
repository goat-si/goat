import { webT, useWebT } from "../../i18n/index";
import { useTimelineThreadId } from "../../timeline/threadContext.ts";
// Seam (lane P3-F): replaces v1 apps/web/src/components/files/useDirectoryEntries.ts @916b5cc. Same hook, same result
// shape and the same request rules (at most 4 listings at once, a folder read once until refreshed, a refresh reads the
// root and marks the rest stale for `revalidate`, an unchanged listing publishes nothing), but listings come from the
// GOAT 2 host (`workspace_list_entries`) instead of v1's environment RPC atoms.
// New in GOAT 2 (PRD part3/files.md 4, "watch only open folders"): the hook watches the root plus every folder the tree
// has open and listed (`subscribe_workspace`). It learns which folders are open from v1's own expansion record
// (fileTreeExpansion.ts readExpandedDirectories, written by FileBrowserPanel on every expand and collapse) each time
// the tree draws rows (`revalidate`), keeping only folders whose every ancestor is open too (Pierre keeps a child's
// open flag when its parent folds). That record keeps the 100 open folders nearest the root; deeper open folders are
// read again by Refresh. A folder that leaves the watch is marked stale, so it is read again when it shows again.
// Host-driven reads (`workspace_watching`, `workspace_changed`) do not spin the refresh button. A refused watch shows
// as the panel's error ("Live updates stopped"), and Refresh subscribes again; a folder the host could not watch is
// marked stale.
// Also new: `gitStatus`, the workspace's changed paths for the tree's git colours (PRD part3/files.md; v1's tree only
// dimmed ignored files). Asked of the host (`workspace_git_status`) after the root is read, on Refresh and after a
// watched folder changes (a burst asks once). A failed ask keeps the last colours.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ProjectEntry } from "@goat2/contracts";
import {
  isAbsoluteWorkspacePath,
  joinWorkspaceDirectoryPath,
  stripWorkspaceDirectoryPrefix,
} from "../../files/fileReadError.ts";
import { hasParentDirSegment } from "../../files/filesBrowseRoot.ts";
import { useEffect, useRef, useState } from "react";

import { useCardsSelector, useClient, useHostSelector } from "../../host/HostProvider.tsx";
import type { WorkspaceWatchFrame } from "../../host/client.ts";
import { findThreadCard, threadKeyParts } from "../../host/threadIdentity.ts";
import { useLatestRef, useStableCallback } from "../../lib/useLatest.ts";
import { readExpandedDirectories } from "./fileTreeExpansion";
import "../../i18n/groups/fileView.ts";

type Watch = ReturnType<ReturnType<typeof useClient>["watchWorkspace"]>;

/** One changed path for Pierre's `setGitStatus` (the host's statuses use Pierre's names). */
export interface WorkspaceGitStatusRow {
  readonly path: string;
  readonly status: "added" | "deleted" | "modified" | "renamed" | "untracked";
}
const TREE_GIT_STATUSES = new Set(["added", "deleted", "modified", "renamed", "untracked"]);
/** How long a burst of folder changes waits before the git status is asked again. */
const GIT_STATUS_SETTLE_MS = 300;

/** Runs one bounded directory listing task while guaranteeing concurrency slot release on any throw. */
async function runWithConcurrencySlot<T>(
  running: { current: number },
  waiting: { current: Array<() => void> },
  task: () => Promise<T>,
): Promise<T> {
  if (running.current >= 4) {
    await new Promise<void>((resolve) => waiting.current.push(resolve));
  } else {
    running.current++;
  }
  try {
    return await task();
  } finally {
    const next = waiting.current.shift();
    if (next) next();
    else running.current--;
  }
}

/** The folders to watch: the root plus every listed open folder whose ancestors are all open. */
export function openWatchSet(expanded: readonly string[], listed: (path: string) => boolean): string[] {
  const open = new Set(expanded.map((path) => path.replace(/\/$/, "")));
  const shown = (path: string) => {
    for (let end = path.lastIndexOf("/"); end > 0; end = path.lastIndexOf("/", end - 1)) {
      if (!open.has(path.slice(0, end))) return false;
    }
    return true;
  };
  return [...new Set(["", ...[...open].filter((path) => path !== "" && listed(path) && shown(path))])].sort();
}

export function useDirectoryEntries(
  environmentId: EnvironmentId,
  cwd: string,
  options?: {
    readonly hostFolder?: boolean;
    readonly workspaceRoot?: string;
    readonly baseDirectory?: string;
  },
) {
  const t = useWebT();
  const client = useClient();
  const threadId = useTimelineThreadId();
  const hostFolder = options?.hostFolder === true;
  const workspaceRoot = options?.workspaceRoot ?? cwd;
  const isRemoteThread = useCardsSelector(
    (s) =>
      threadId !== null &&
      (findThreadCard(s.state.cards, threadId)?.machine != null || threadKeyParts(threadId) !== null),
    Object.is,
  );
  // Explicit `baseDirectory` (used by switched Files roots on both local and remote threads) always
  // keeps `cwd = workspaceRoot` + `threadId` so worktree threads pass host checks and external roots
  // enforce ExternalDocumentRead policy uniformly. Legacy inline `hostFolder` omits `threadId` locally.
  const baseDirectory =
    options?.baseDirectory !== undefined
      ? options.baseDirectory
      : hostFolder && isRemoteThread
        ? cwd
        : "";
  const listCwd = baseDirectory.length > 0 ? workspaceRoot : cwd;
  const listScope =
    threadId && (baseDirectory.length > 0 || !hostFolder) ? { threadId } : undefined;
  const watchDisabled = baseDirectory.length > 0 || (hostFolder && isRemoteThread);
  const gitStatusDisabled = hostFolder || baseDirectory.length > 0;
  const connection = useHostSelector((s) => s.connection, Object.is);
  const [directories, setDirectories] = useState(new Map<string, readonly ProjectEntry[]>());
  const [errors, setErrors] = useState(new Map<string, string>());
  const [pending, setPending] = useState(1);
  const [loadingDirectories, setLoadingDirectories] = useState<ReadonlySet<string>>(
    () => new Set([""]),
  );
  const requests = useRef(new Map<string, Promise<void>>());
  const followUpRefreshes = useRef(new Map<string, Promise<void>>());
  const listings = useRef(new Map<string, readonly ProjectEntry[]>());
  const loaded = useRef(new Set<string>());
  const requested = useRef(new Set<string>());
  // Listed folders a refresh has not read again yet. `revalidate` reads one once it is on screen.
  const stale = useRef(new Set<string>());
  const active = useRef(true);
  const effectGeneration = useRef(0);
  const running = useRef(0);
  const waiting = useRef<Array<() => void>>([]);
  const watch = useRef<Watch | null>(null);
  const watched = useRef<readonly string[]>([""]);
  const syncQueued = useRef(false);
  const [watchError, setWatchError] = useState<string | { readonly folders: readonly string[] } | null>(null);
  const [gitStatus, setGitStatus] = useState<readonly WorkspaceGitStatusRow[]>([]);
  // Git was too slow for the whole answer (a folder across the WSL boundary): new files are not in it.
  const [gitStatusPartial, setGitStatusPartial] = useState(false);
  const gitStatusTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  // One ask at a time (lane C review: each ask is a git run of up to 10 s): an ask while one runs is kept
  // for when it ends, so the last change is always covered. A newer status not yet known to this tree is
  // left uncoloured.
  const gitStatusRunning = useRef(false);
  const gitStatusAgain = useRef(false);
  const askGitStatus = () => {
    if (gitStatusDisabled) return;
    if (gitStatusRunning.current) {
      gitStatusAgain.current = true;
      return;
    }
    gitStatusRunning.current = true;
    const settle = (
      list: { readonly entries: ReadonlyArray<{ path: string; status: string }>; readonly degradedReason?: string } | undefined,
    ) => {
      gitStatusRunning.current = false;
      if (!active.current) return;
      if (list) {
        setGitStatus(
          list.entries.filter((entry): entry is WorkspaceGitStatusRow => TREE_GIT_STATUSES.has(entry.status)),
        );
        setGitStatusPartial(list.degradedReason !== undefined);
      }
      if (gitStatusAgain.current) {
        gitStatusAgain.current = false;
        askGitStatus();
      }
    };
    void client.workspaceGitStatus(cwd, threadId ? { threadId } : undefined).then(
      (result) => settle(result.ok ? result.value?.workspaceGitStatus : undefined),
      () => settle(undefined),
    );
  };
  const scheduleGitStatus = () => {
    if (gitStatusTimer.current !== null) return;
    gitStatusTimer.current = setTimeout(() => {
      gitStatusTimer.current = null;
      if (active.current) askGitStatus();
    }, GIT_STATUS_SETTLE_MS);
  };

  /** Watches the root and the open folders the tree has listed; called after rows draw and listings land. */
  const syncWatch = () => {
    syncQueued.current = false;
    if (!active.current) return;
    const next = openWatchSet(readExpandedDirectories(`${environmentId}:${cwd}`), (path) => listings.current.has(path));
    const previous = watched.current;
    if (next.length === previous.length && next.every((path, index) => path === previous[index])) return;
    // A folder no longer watched may change unseen: read it again when it next shows.
    for (const path of previous) if (!next.includes(path)) stale.current.add(path);
    watched.current = next;
    watch.current?.update(next);
  };
  const scheduleWatchSync = () => {
    if (syncQueued.current) return;
    syncQueued.current = true;
    setTimeout(syncWatch, 0);
  };

  const startRequest = (directoryPath: string, refresh: boolean, silent: boolean): Promise<void> => {
    if (directoryPath.length > 0 && hasParentDirSegment(directoryPath)) {
      if (!silent) setPending((count) => Math.max(0, count - 1));
      if (!refresh) {
        setLoadingDirectories((previous) => {
          const next = new Set(previous);
          next.delete(directoryPath);
          return next;
        });
      }
      setErrors((previous) => new Map(previous).set(directoryPath, webT("files.loadFolderFailed")));
      return Promise.resolve();
    }
    const requestGeneration = effectGeneration.current;
    loaded.current.add(directoryPath);
    requested.current.add(directoryPath);
    stale.current.delete(directoryPath);
    const request = runWithConcurrencySlot(running, waiting, async () => {
      const wireDirectoryPath = joinWorkspaceDirectoryPath(baseDirectory, directoryPath);
      return active.current && effectGeneration.current === requestGeneration
        ? await client.workspaceListEntries(listCwd, wireDirectoryPath, listScope)
        : undefined;
    })
      .then((result) => {
        if (!active.current || effectGeneration.current !== requestGeneration || !result) return;
        const listing = result.ok ? result.value?.workspaceListing : undefined;
        if (listing) {
          const normalizedEntries =
            baseDirectory.length === 0
              ? listing.entries
              : listing.entries.flatMap((entry) => {
                  const stripped = stripWorkspaceDirectoryPrefix(entry.path, baseDirectory);
                  if (
                    stripped.length === 0 ||
                    (stripped === entry.path && isAbsoluteWorkspacePath(entry.path))
                  ) {
                    return [];
                  }
                  return stripped === entry.path ? [entry] : [{ ...entry, path: stripped }];
                });
          const children = normalizedEntries.filter(
            (entry) =>
              entry.path.slice(0, Math.max(0, entry.path.lastIndexOf("/"))) === directoryPath,
          ) as unknown as readonly ProjectEntry[];
          const listed = listings.current.get(directoryPath);
          const next = new Map(listings.current).set(directoryPath, children);
          // A refresh that finds a folder as it was publishes nothing, so the tree is not rebuilt.
          const unchanged =
            listed?.length === children.length &&
            children.every((entry, index) => {
              const known = listed[index];
              return (
                known !== undefined &&
                entry.path === known.path &&
                entry.kind === known.kind &&
                entry.ignored === known.ignored
              );
            });
          if (!unchanged) {
            listings.current = next;
            setDirectories(next);
            scheduleWatchSync();
          }
          setErrors((previous) => {
            if (!previous.has(directoryPath)) return previous;
            const remaining = new Map(previous);
            remaining.delete(directoryPath);
            return remaining;
          });
        } else {
          loaded.current.delete(directoryPath);
          const message = (!result.ok && result.error?.message) || webT("files.loadFolderFailed");
          setErrors((previous) => new Map(previous).set(directoryPath, message));
        }
      })
      .finally(() => {
        if (effectGeneration.current !== requestGeneration) return;
        requests.current.delete(directoryPath);
        if (!active.current) return;
        if (!silent) setPending((count) => count - 1);
        if (!refresh)
          setLoadingDirectories((previous) => {
            const next = new Set(previous);
            next.delete(directoryPath);
            return next;
          });
      });
    requests.current.set(directoryPath, request);
    return request;
  };

  const load = function loadDirectory(directoryPath: string, refresh = false, silent = false): Promise<void> {
    const existing = requests.current.get(directoryPath);
    if (existing) {
      if (!refresh) return existing;
      let followUp = followUpRefreshes.current.get(directoryPath);
      if (!followUp) {
        followUp = existing.then(() => {
          followUpRefreshes.current.delete(directoryPath);
          if (active.current) return loadDirectory(directoryPath, true, silent);
        });
        followUpRefreshes.current.set(directoryPath, followUp);
      }
      return followUp;
    }
    if (!refresh && loaded.current.has(directoryPath)) return Promise.resolve();
    if (!silent) setPending((count) => count + 1);
    if (!refresh) setLoadingDirectories((previous) => new Set(previous).add(directoryPath));
    return startRequest(directoryPath, refresh, silent);
  };
  // No render-time `ref.current =` here: one made React Compiler skip this hook, so `load` and `entries` took a new
  // identity every render and FileBrowserPanel's effects (keyed on them) re-ran on every failed listing's state update.
  const loadRef = useLatestRef(load);
  // One `load` identity for the hook's lifetime, so callers such as FileBrowserPanel's
  // `useEffect(..., [load, selectedPath])` do not re-trigger ancestor loads when a listing fails.
  const stableLoad = useStableCallback(load);

  const receive = (frame: WorkspaceWatchFrame) => {
    if (!active.current) return;
    if (frame.type === "error") {
      setWatchError(frame.message || frame.code);
      return;
    }
    if (frame.type === "workspace_watching") {
      // Not watched (gone, or the OS refused): read it again whenever it shows.
      for (const path of frame.failed ?? []) stale.current.add(path);
      const failed = frame.failed ?? [];
      setWatchError(failed.length === 0 ? null : { folders: failed });
    }
    const reread =
      frame.type === "workspace_changed" && frame.overflow ? watched.current : frame.directories;
    // A folder whose last read failed is no longer "loaded"; it was requested, so it is read again too.
    for (const path of reread) if (requested.current.has(path)) void loadRef.current(path, true, true);
    if (frame.type === "workspace_changed") scheduleGitStatus();
  };
  const receiveRef = useLatestRef(receive);

  const subscribe = () => {
    watch.current?.close();
    if (watchDisabled) {
      watch.current = null;
      return;
    }
    watch.current = client.watchWorkspace(
      cwd,
      watched.current,
      (frame) => receiveRef.current(frame),
      listScope,
    );
  };
  useEffect(() => {
    active.current = true;
    const isRerun = effectGeneration.current > 0;
    effectGeneration.current += 1;
    if (isRerun) {
      requests.current.clear();
      followUpRefreshes.current.clear();
      loaded.current.clear();
      requested.current.clear();
      stale.current.clear();
      watched.current = [""];
      listings.current = new Map();
      setDirectories(new Map());
      setErrors(new Map());
      setGitStatus([]);
      setGitStatusPartial(false);
      setWatchError(null);
      setPending(1);
      setLoadingDirectories(new Set([""]));
    }
    if (!requests.current.has("") && !loaded.current.has("")) void startRequest("", false, false);
    subscribe();
    askGitStatus();
    return () => {
      active.current = false;
      effectGeneration.current += 1;
      watch.current?.close();
      watch.current = null;
      if (gitStatusTimer.current !== null) clearTimeout(gitStatusTimer.current);
      gitStatusTimer.current = null;
    };
    // v1 keys this effect on its request function; the panel remounts for another cwd. The request helpers it calls
    // read only refs and the inputs listed here.
  }, [client, cwd, threadId, isRemoteThread, listCwd, baseDirectory]);

  // A folder read fails at once while the host is unreachable; read it again once the connection is back
  // rather than leaving the error until someone retries by hand (v1 followed the session generation).
  useEffect(() => {
    if (connection !== "open") return;
    for (const path of errors.keys()) void loadRef.current(path);
    // Keyed on the connection only: failed directory reads are retried when the connection reopens.
  }, [connection]);

  const entries: ProjectEntry[] = [];
  const visit = (path: string) => {
    for (const entry of directories.get(path) ?? []) {
      entries.push(entry);
      if (entry.kind === "directory") visit(entry.path);
    }
  };
  visit("");

  const reachableDirectories = new Set([
    "",
    ...entries.filter((entry) => entry.kind === "directory").map((entry) => entry.path),
  ]);

  // Reads the root again and leaves every other listed folder to `revalidate`, so a refresh costs
  // what is on screen rather than every folder the tree has listed.
  const refresh = () => {
    if (!active.current) return;
    if (watchError !== null) {
      setWatchError(null);
      subscribe();
    }
    for (const path of requested.current) if (path !== "") stale.current.add(path);
    void load("", true);
    askGitStatus();
  };

  /** Reads again the stale listings that put a row on screen: `directoryPath` and its ancestors. */
  const revalidate = (directoryPath: string) => {
    if (!active.current) return;
    scheduleWatchSync();
    for (
      let end = directoryPath.length;
      end > 0 && stale.current.size > 0;
      end = directoryPath.lastIndexOf("/", end - 1)
    ) {
      const path = directoryPath.slice(0, end);
      if (stale.current.delete(path)) void load(path, true);
    }
  };

  return {
    entries,
    gitStatus,
    gitStatusPartial,
    load: stableLoad,
    refresh,
    revalidate,
    isPending: pending > 0,
    loadingDirectories,
    ready: directories.has(""),
    error:
      [...errors].find(([path]) => reachableDirectories.has(path))?.[1] ??
      (watchError === null
        ? null
        : typeof watchError === "string"
          ? t("fileView.watch.stopped", { reason: watchError })
          : t("fileView.watch.foldersFailed", {
              folders: watchError.folders.map((path) => path || t("fileView.watch.workspaceRoot")).join(", "),
            })),
  };
}
