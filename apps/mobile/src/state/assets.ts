import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { ConnectionTarget, Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import { resolveFilesystemReadAccess } from "@goat/client-runtime/state/filesystem";
import {
  assetUrlStateFromResult,
  blockedAssetUrlState,
  createAssetEnvironmentAtoms,
  createProjectFaviconUrlAtomFamily,
  EMPTY_ASSET_URL_ATOM,
  makeRevisionedAssetUrlFamily,
  MISSING_FILE_ACCESS_MESSAGE,
} from "@goat/client-runtime/state/assets";
import { squashAtomCommandFailure } from "@goat/client-runtime/state/runtime";
import {
  AuthFilesystemReadScope,
  EnvironmentAuthorizationError,
  type AssetCreateUrlResult,
  type AssetResource,
  type EnvironmentId,
} from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Equal from "effect/Equal";
import * as Hash from "effect/Hash";
import { AsyncResult, Atom } from "effect/reactivity";
import { useCallback, useContext, useEffect } from "react";

import {
  classifyPenMediaKind,
  extractPenRequestPath,
  fetchPenAssetToCache,
  isPenHttpUrl,
  isPenTarget,
  peekPenMediaStreamUrl,
  PenAssetHttpError,
  promotePenAssetFetch,
  resolvePenMediaStreamUrl,
  type PenHttpPriority,
  type PenMediaKind,
} from "../connection/penHttpTunnel";
import { connectionAtomRuntime } from "../connection/runtime";
import { projectFaviconDatabaseCache } from "../lib/projectFaviconDatabaseCache";
import { type AssetUrlState, deriveAssetUrlState } from "./asset-url-state";
import { environmentProjectCloneListAtom } from "./projectClones";
import { environmentSession, usePreparedConnection } from "./session";
import { useEnvironmentPresentation } from "./presentation";
import { useEnvironmentQuery } from "./query";
import { useAtomQueryRunner } from "./use-atom-query-runner";

export type { AssetUrlFailureReason, AssetUrlState } from "./asset-url-state";

export const assetEnvironment = createAssetEnvironmentAtoms(connectionAtomRuntime);

export const projectFaviconUrlAtom = createProjectFaviconUrlAtomFamily({
  imageCache: projectFaviconDatabaseCache,
  createUrl: assetEnvironment.createUrl,
  preparedConnection: environmentSession.preparedConnectionValueAtom,
  projectClones: environmentProjectCloneListAtom,
});

const revisionedAssetUrl = makeRevisionedAssetUrlFamily(assetEnvironment.createUrl);

const EMPTY_PEN_ASSET_ATOM = Atom.make(AsyncResult.initial<string, unknown>(false)).pipe(
  Atom.withLabel("mobile:pen-asset:empty"),
);

const MAX_PEN_AUTO_RESIGN_RETRIES = 1;

interface PenAutoResignState {
  readonly count: number;
  readonly explicitRetryUrl: string | null;
}

const penAutoResignStateUnder = new WeakMap<object, Map<string, PenAutoResignState>>();

function penAutoResignMapFor(registry: object): Map<string, PenAutoResignState> {
  let map = penAutoResignStateUnder.get(registry);
  if (map === undefined) {
    map = new Map();
    penAutoResignStateUnder.set(registry, map);
  }
  return map;
}

function penAssetResourceKey(environmentId: EnvironmentId, resource: AssetResource): string {
  switch (resource._tag) {
    case "attachment":
      return JSON.stringify([environmentId, "attachment", resource.attachmentId]);
    case "workspace-file":
      return JSON.stringify([environmentId, "workspace-file", resource.threadId, resource.path]);
    case "media-file":
      return JSON.stringify([
        environmentId,
        "media-file",
        resource.threadId,
        resource.path,
        resource.disposition ?? null,
        resource.hostOnly ?? false,
      ]);
    case "draft-workspace-file":
      return JSON.stringify([environmentId, "draft-workspace-file", resource.cwd, resource.path]);
    case "tool-output-image":
      return JSON.stringify([
        environmentId,
        "tool-output-image",
        resource.threadId,
        resource.itemId,
        resource.index,
      ]);
    case "project-favicon":
      return JSON.stringify([
        environmentId,
        "project-favicon",
        resource.cwd,
        resource.path ?? null,
      ]);
    case "native-app-icon":
      return JSON.stringify([environmentId, "native-app-icon", resource.app]);
    case "github-media":
      return JSON.stringify([
        environmentId,
        "github-media",
        resource.cwd,
        resource.url,
        resource.repository ?? null,
      ]);
    case "note-file":
      return JSON.stringify([
        environmentId,
        "note-file",
        resource.path,
        resource.disposition ?? null,
      ]);
  }
}

class PenAssetFileKey implements Equal.Equal {
  constructor(
    readonly target: Goat2PenConnectionTarget,
    readonly relativeUrl: string,
    readonly sourceAtom: Atom.Atom<unknown> | null,
    readonly resourceKey: string | null,
    readonly initialPriority: PenHttpPriority = "normal",
    readonly mediaKind?: PenMediaKind,
  ) {}
  [Equal.symbol](that: unknown): boolean {
    return (
      that instanceof PenAssetFileKey &&
      that.target.nodeId === this.target.nodeId &&
      that.relativeUrl === this.relativeUrl &&
      that.sourceAtom === this.sourceAtom &&
      that.resourceKey === this.resourceKey
    );
  }
  [Hash.symbol](): number {
    return Hash.string(
      `${this.target.nodeId}\u0000${this.relativeUrl}\u0000${this.resourceKey ?? ""}`,
    );
  }
}

const penAssetFileAtom = Atom.family((key: PenAssetFileKey) =>
  Atom.make((get) =>
    Effect.tryPromise({
      try: (signal) => {
        const isVideo =
          key.mediaKind === "video" || classifyPenMediaKind(key.relativeUrl) === "video";
        return isVideo
          ? resolvePenMediaStreamUrl({
              target: key.target,
              relativeUrl: key.relativeUrl,
              priority: key.initialPriority,
              signal,
            })
          : fetchPenAssetToCache({
              target: key.target,
              relativeUrl: key.relativeUrl,
              priority: key.initialPriority,
              ...(key.mediaKind !== undefined ? { mediaKind: key.mediaKind } : {}),
              signal,
            });
      },
      catch: (cause) => cause,
    }).pipe(
      Effect.tap(() =>
        Effect.sync(() => {
          if (key.resourceKey !== null) {
            penAutoResignMapFor(get.registry).delete(key.resourceKey);
          }
        }),
      ),
      Effect.tapError((cause) =>
        Effect.sync(() => {
          if (
            key.sourceAtom !== null &&
            key.resourceKey !== null &&
            cause instanceof PenAssetHttpError &&
            (cause.status === 401 || cause.status === 403 || cause.status === 404)
          ) {
            const retries = penAutoResignMapFor(get.registry);
            const current = retries.get(key.resourceKey);
            if (current?.explicitRetryUrl === key.relativeUrl) {
              retries.set(key.resourceKey, {
                count: MAX_PEN_AUTO_RESIGN_RETRIES,
                explicitRetryUrl: null,
              });
              return;
            }
            const count = current?.count ?? 0;
            if (count < MAX_PEN_AUTO_RESIGN_RETRIES) {
              retries.set(key.resourceKey, { count: count + 1, explicitRetryUrl: null });
              get.refresh(key.sourceAtom);
            }
          }
        }),
      ),
    ),
  ).pipe(Atom.setIdleTTL(0), Atom.withLabel("mobile:pen-asset-file")),
);

function safePenRequestPath(url: string): string | null {
  try {
    return extractPenRequestPath(url);
  } catch {
    return null;
  }
}

function isPenConnection(connection: {
  readonly target?: ConnectionTarget;
  readonly httpBaseUrl: string;
}): boolean {
  return isPenTarget(connection.target) || isPenHttpUrl(connection.httpBaseUrl);
}

function isKnownMissingFileAccess(blocked: ReturnType<typeof blockedAssetUrlState>): boolean {
  return blocked?._tag === "Failure" && blocked.reason === "missing-file-access";
}

function useAssetFileAccess(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
) {
  const fileAccessSession = useEnvironmentQuery(
    environmentId === null ? null : environmentSession.sessionStateAtom(environmentId),
  );
  const fileEnvironment = useEnvironmentPresentation(environmentId);
  const fileAccess = resolveFilesystemReadAccess({
    isCatalogReady: fileEnvironment.isReady,
    connection: fileEnvironment.presentation?.connection ?? null,
    session: fileAccessSession.data,
    sessionError: fileAccessSession.error,
  });
  const blocked = blockedAssetUrlState(resource, fileAccess);
  return { fileEnvironment, blocked };
}

async function resolveRefreshedAssetUrl(
  result: AsyncResult.AsyncResult<AssetCreateUrlResult, unknown>,
  connection: { readonly target?: ConnectionTarget; readonly httpBaseUrl: string },
  options?: {
    readonly reportError?: boolean | undefined;
    readonly registry?: object | undefined;
    readonly resourceKey?: string | undefined;
  },
): Promise<string | null> {
  const state = assetUrlStateFromResult(result, connection.httpBaseUrl);
  if (state._tag !== "Success") return null;
  if (isPenTarget(connection.target) || isPenHttpUrl(state.url)) {
    if (!isPenTarget(connection.target)) return null;
    const relativeUrl = safePenRequestPath(state.url);
    if (relativeUrl === null) return null;
    if (options?.registry !== undefined && options.resourceKey !== undefined) {
      penAutoResignMapFor(options.registry).set(options.resourceKey, {
        count: 0,
        explicitRetryUrl: relativeUrl,
      });
    }
    try {
      const localUri =
        classifyPenMediaKind(relativeUrl) === "video"
          ? await resolvePenMediaStreamUrl({
              target: connection.target,
              relativeUrl,
              priority: "high",
            })
          : await fetchPenAssetToCache({
              target: connection.target,
              relativeUrl,
              priority: "high",
            });
      if (options?.registry !== undefined && options.resourceKey !== undefined) {
        penAutoResignMapFor(options.registry).delete(options.resourceKey);
      }
      return localUri;
    } catch (error) {
      if (options?.reportError) throw error;
      return null;
    }
  }
  return state.url;
}

export interface AssetUrlLoadOptions {
  readonly priority?: PenHttpPriority;
  readonly mediaKind?: PenMediaKind;
}

/**
 * Pass `revision` for a host file whose bytes can change under the same path; each new
 * revision re-mints the URL so the image reloads.
 */
export function useAssetUrlState(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
  revision?: string | null,
  options?: AssetUrlLoadOptions,
): AssetUrlState {
  const { fileEnvironment, blocked } = useAssetFileAccess(environmentId, resource);
  const preparedConnection = usePreparedConnection(environmentId);
  const connectionPhase = fileEnvironment.presentation?.connection.phase ?? "available";
  const assetQueryAtom =
    blocked !== null || environmentId === null || resource === null
      ? EMPTY_ASSET_URL_ATOM
      : revision === undefined
        ? assetEnvironment.createUrl({ environmentId, input: { resource } })
        : revisionedAssetUrl({ environmentId, input: { resource }, revision });
  const result = useAtomValue(assetQueryAtom);
  const shared =
    blocked ??
    assetUrlStateFromResult(
      result,
      preparedConnection._tag === "Some" ? preparedConnection.value.httpBaseUrl : null,
    );
  const derived = deriveAssetUrlState({
    connectionPhase,
    shared: shared._tag === "Failure" && result.waiting ? { _tag: "Loading" } : shared,
  });
  const penTarget =
    preparedConnection._tag === "Some" && isPenTarget(preparedConnection.value.target)
      ? preparedConnection.value.target
      : null;
  const needsPenCache =
    derived._tag === "Success" && (isPenHttpUrl(derived.url) || penTarget !== null);
  const penRelativeUrl = needsPenCache ? safePenRequestPath(derived.url) : null;
  const resourceKey =
    environmentId !== null && resource !== null ? penAssetResourceKey(environmentId, resource) : null;
  const loadPriority = options?.priority ?? "normal";
  const loadMediaKind = options?.mediaKind;
  useEffect(() => {
    if (penTarget !== null && penRelativeUrl !== null && loadPriority === "high") {
      promotePenAssetFetch(penTarget, penRelativeUrl, "high");
    }
  }, [penTarget, penRelativeUrl, loadPriority]);
  const penAsset = useAtomValue(
    needsPenCache && penTarget !== null && penRelativeUrl !== null
      ? penAssetFileAtom(
          new PenAssetFileKey(
            penTarget,
            penRelativeUrl,
            assetQueryAtom === EMPTY_ASSET_URL_ATOM ? null : assetQueryAtom,
            resourceKey,
            loadPriority,
            loadMediaKind,
          ),
        )
      : EMPTY_PEN_ASSET_ATOM,
  );
  if (!needsPenCache) return derived;
  if (penTarget === null || penRelativeUrl === null) {
    return { _tag: "Failure", reason: "disconnected" };
  }
  if (penAsset._tag === "Success") {
    return { ...derived, url: penAsset.value };
  }
  if (penAsset._tag === "Failure") {
    return result.waiting ? { _tag: "Loading" } : { _tag: "Failure", reason: "failed" };
  }
  const cachedUri = peekPenMediaStreamUrl(penTarget, penRelativeUrl);
  return cachedUri !== null ? { ...derived, url: cachedUri } : { _tag: "Loading" };
}

export function useAssetUrl(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
  options?: AssetUrlLoadOptions,
): string | null {
  const state = useAssetUrlState(environmentId, resource, undefined, options);
  return state._tag === "Success" ? state.url : null;
}

/** Explicit playback and sharing must reauthorize files that may have been replaced on disk. */
export function useRefreshAssetUrl(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
  options?: { reportError?: boolean },
): () => Promise<string | null> {
  const registry = useContext(RegistryContext);
  const connection = usePreparedConnection(environmentId);
  const { blocked } = useAssetFileAccess(environmentId, resource);
  const httpBaseUrl = connection._tag === "Some" ? connection.value.httpBaseUrl : null;
  const createUrl = useAtomQueryRunner(assetEnvironment.createUrl, {
    refresh: true,
    reportFailure: false,
  });
  return useCallback(async () => {
    if (environmentId === null || resource === null || httpBaseUrl === null) return null;
    const connectionAtom = environmentSession.preparedConnectionValueAtom(environmentId);
    const currentConnection = registry.get(connectionAtom);
    if (currentConnection._tag === "None") return null;
    if (isPenConnection(currentConnection.value) && isKnownMissingFileAccess(blocked)) {
      if (options?.reportError) {
        throw new EnvironmentAuthorizationError({
          message: MISSING_FILE_ACCESS_MESSAGE,
          requiredScope: AuthFilesystemReadScope,
        });
      }
      return null;
    }
    const resourceKey = penAssetResourceKey(environmentId, resource);
    const result = await createUrl({ environmentId, input: { resource } });
    penAutoResignMapFor(registry).delete(resourceKey);
    if (options?.reportError && result._tag === "Failure") throw squashAtomCommandFailure(result);
    // Signing can wait through a reconnect; use the destination connection that answered.
    const nextConnection = registry.get(connectionAtom);
    if (nextConnection._tag === "None") return null;
    if (isPenConnection(nextConnection.value) && isKnownMissingFileAccess(blocked)) {
      if (options?.reportError) {
        throw new EnvironmentAuthorizationError({
          message: MISSING_FILE_ACCESS_MESSAGE,
          requiredScope: AuthFilesystemReadScope,
        });
      }
      return null;
    }
    return resolveRefreshedAssetUrl(result, nextConnection.value, {
      reportError: options?.reportError,
      registry,
      resourceKey,
    });
  }, [blocked, createUrl, environmentId, httpBaseUrl, registry, resource, options?.reportError]);
}
