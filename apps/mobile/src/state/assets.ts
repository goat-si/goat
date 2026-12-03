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
} from "@goat/client-runtime/state/assets";
import { squashAtomCommandFailure } from "@goat/client-runtime/state/runtime";
import type { AssetCreateUrlResult, AssetResource, EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Equal from "effect/Equal";
import * as Hash from "effect/Hash";
import { AsyncResult, Atom } from "effect/reactivity";
import { useCallback, useContext } from "react";

import {
  extractPenRequestPath,
  fetchPenAssetToCache,
  isPenHttpUrl,
  isPenTarget,
  peekPenAssetCache,
  PenAssetHttpError,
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

const retriedExpiredPenAtoms = new WeakMap<Atom.Atom<unknown>, string>();

class PenAssetFileKey implements Equal.Equal {
  constructor(
    readonly target: Goat2PenConnectionTarget,
    readonly relativeUrl: string,
    readonly sourceAtom: Atom.Atom<unknown> | null,
  ) {}
  [Equal.symbol](that: unknown): boolean {
    return (
      that instanceof PenAssetFileKey &&
      that.target.nodeId === this.target.nodeId &&
      that.relativeUrl === this.relativeUrl &&
      that.sourceAtom === this.sourceAtom
    );
  }
  [Hash.symbol](): number {
    return Hash.string(`${this.target.nodeId}\u0000${this.relativeUrl}`);
  }
}

const penAssetFileAtom = Atom.family((key: PenAssetFileKey) =>
  Atom.make((get) =>
    Effect.tryPromise({
      try: (signal) =>
        fetchPenAssetToCache({
          target: key.target,
          relativeUrl: key.relativeUrl,
          signal,
        }),
      catch: (cause) => cause,
    }).pipe(
      Effect.tap(() =>
        Effect.sync(() => {
          if (key.sourceAtom !== null) retriedExpiredPenAtoms.delete(key.sourceAtom);
        }),
      ),
      Effect.tapError((cause) =>
        Effect.sync(() => {
          if (
            key.sourceAtom !== null &&
            cause instanceof PenAssetHttpError &&
            (cause.status === 401 || cause.status === 403 || cause.status === 404) &&
            retriedExpiredPenAtoms.get(key.sourceAtom) !== key.relativeUrl
          ) {
            retriedExpiredPenAtoms.set(key.sourceAtom, key.relativeUrl);
            get.refresh(key.sourceAtom);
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

async function resolveRefreshedAssetUrl(
  result: AsyncResult.AsyncResult<AssetCreateUrlResult, unknown>,
  connection: { readonly target?: ConnectionTarget; readonly httpBaseUrl: string },
  reportError?: boolean,
): Promise<string | null> {
  const state = assetUrlStateFromResult(result, connection.httpBaseUrl);
  if (state._tag !== "Success") return null;
  if (isPenTarget(connection.target) || isPenHttpUrl(state.url)) {
    if (!isPenTarget(connection.target)) return null;
    const relativeUrl = safePenRequestPath(state.url);
    if (relativeUrl === null) return null;
    try {
      return await fetchPenAssetToCache({
        target: connection.target,
        relativeUrl,
      });
    } catch (error) {
      if (reportError) throw error;
      return null;
    }
  }
  return state.url;
}

/**
 * Pass `revision` for a host file whose bytes can change under the same path; each new
 * revision re-mints the URL so the image reloads.
 */
export function useAssetUrlState(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
  revision?: string | null,
): AssetUrlState {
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
  const penAsset = useAtomValue(
    needsPenCache && penTarget !== null && penRelativeUrl !== null
      ? penAssetFileAtom(
          new PenAssetFileKey(
            penTarget,
            penRelativeUrl,
            assetQueryAtom === EMPTY_ASSET_URL_ATOM ? null : assetQueryAtom,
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
    return { _tag: "Failure", reason: "failed" };
  }
  const cachedUri = peekPenAssetCache(penTarget, penRelativeUrl);
  return cachedUri !== null ? { ...derived, url: cachedUri } : { _tag: "Loading" };
}

export function useAssetUrl(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
): string | null {
  const state = useAssetUrlState(environmentId, resource);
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
  const httpBaseUrl = connection._tag === "Some" ? connection.value.httpBaseUrl : null;
  const createUrl = useAtomQueryRunner(assetEnvironment.createUrl, {
    refresh: true,
    reportFailure: false,
  });
  return useCallback(async () => {
    if (environmentId === null || resource === null || httpBaseUrl === null) return null;
    const connectionAtom = environmentSession.preparedConnectionValueAtom(environmentId);
    if (registry.get(connectionAtom)._tag === "None") return null;
    const result = await createUrl({ environmentId, input: { resource } });
    if (options?.reportError && result._tag === "Failure") throw squashAtomCommandFailure(result);
    // Signing can wait through a reconnect; use the destination connection that answered.
    const nextConnection = registry.get(connectionAtom);
    if (nextConnection._tag === "None") return null;
    return resolveRefreshedAssetUrl(result, nextConnection.value, options?.reportError);
  }, [createUrl, environmentId, httpBaseUrl, registry, resource, options?.reportError]);
}
