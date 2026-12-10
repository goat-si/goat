import { scopeThreadRef, type ScopedThreadRefOf } from "./scopedRefs.ts";

// A dispatching environment's remote launches, grouped by host. The environment and thread id types
// and the launch record stay generic, so a caller with branded ids and full records gets them back.

/** The fields of a host's remote launch record (RemoteLaunch) this reads; the record passes through whole. */
export interface RemoteLaunchInput<T extends string = string> {
  /** SSH alias on the dispatching environment. */
  readonly host: string;
  /** Null while the launch is in flight, or when its outcome was lost. */
  readonly threadId: T | null;
  readonly title: string | null;
}

export interface RemoteLaunchShell<E extends string = string, T extends string = string> {
  readonly environmentId: E;
  readonly id: T;
  readonly title: string;
  /** Who launched the thread; a null environment is the thread's own. */
  readonly source: { readonly launchedBy?: { readonly environmentId: E | null } | undefined };
}

export interface PresentedRemoteLaunch<
  E extends string = string,
  T extends string = string,
  L extends RemoteLaunchInput<T> = RemoteLaunchInput<T>,
> {
  readonly launch: L;
  /** The thread in an environment this client is connected to, when it is loaded. */
  readonly ref: ScopedThreadRefOf<E, T> | null;
  readonly title: string | null;
}

export interface RemoteLaunchHostGroup<
  E extends string = string,
  T extends string = string,
  L extends RemoteLaunchInput<T> = RemoteLaunchInput<T>,
> {
  /** SSH alias on the dispatching environment. */
  readonly host: string;
  /** The host's environment, learned from a thread this client has loaded there. */
  readonly environmentId: E | null;
  readonly launches: ReadonlyArray<PresentedRemoteLaunch<E, T, L>>;
}

/**
 * Finds a remote thread among the shells this client holds. Thread ids are
 * random, but a copied database can repeat one, so a shell whose launcher is
 * the dispatching environment wins, and an id that stays ambiguous resolves
 * to nothing.
 */
export function findRemoteShell<Shell extends RemoteLaunchShell>(
  shells: ReadonlyArray<Shell>,
  dispatcherEnvironmentId: string,
  threadId: string,
): Shell | null {
  const candidates = shells.filter(
    (shell) => shell.id === threadId && shell.environmentId !== dispatcherEnvironmentId,
  );
  if (candidates.length <= 1) return candidates[0] ?? null;
  const launchedHere = candidates.filter(
    (shell) => shell.source.launchedBy?.environmentId === dispatcherEnvironmentId,
  );
  return launchedHere.length === 1 ? (launchedHere[0] ?? null) : null;
}

/**
 * Groups a dispatching environment's remote launches by host, in the order
 * the server listed them (newest first), and resolves each one this client can
 * open. A host whose threads none resolve is one the client is not connected to.
 */
export function presentRemoteLaunches<
  E extends string,
  T extends string,
  L extends RemoteLaunchInput<T>,
>(input: {
  readonly dispatcherEnvironmentId: E;
  readonly launches: ReadonlyArray<L>;
  readonly shells: ReadonlyArray<RemoteLaunchShell<E, T>>;
}): ReadonlyArray<RemoteLaunchHostGroup<E, T, L>> {
  const groups = new Map<
    string,
    { environmentId: E | null; launches: Array<PresentedRemoteLaunch<E, T, L>> }
  >();
  for (const launch of input.launches) {
    const shell =
      launch.threadId === null
        ? null
        : findRemoteShell(input.shells, input.dispatcherEnvironmentId, launch.threadId);
    const group = groups.get(launch.host) ?? { environmentId: null, launches: [] };
    groups.set(launch.host, group);
    group.environmentId ??= shell?.environmentId ?? null;
    group.launches.push({
      launch,
      ref: shell === null ? null : scopeThreadRef(shell.environmentId, shell.id),
      title: shell?.title ?? launch.title,
    });
  }
  return [...groups].map(([host, group]) => ({ host, ...group }));
}
