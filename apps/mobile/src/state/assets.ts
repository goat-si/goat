import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { ConnectionTarget, Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { resolveFilesystemReadAccess } from "@goat2/client-runtime/state/filesystem";
import {
  assetUrlStateFromResult,
  blockedAssetUrlState,
  createAssetEnvironmentAtoms,
  createProjectFaviconUrlAtomFamily,
  EMPTY_ASSET_URL_ATOM,
  GOAT2_INLINE_TOOL_OUTPUT_IMAGE_METHOD,
  makeRevisionedAssetUrlFamily,
  MISSING_FILE_ACCESS_MESSAGE,
  type Goat2InlineToolOutputImageInput,
  type Goat2InlineToolOutputImageResult,
} from "@goat2/client-runtime/state/assets";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import {
  AuthFilesystemReadScope,
  EnvironmentAuthorizationError,
  type AssetCreateUrlResult,
  type AssetResource,
  type EnvironmentId,
} from "@goat2/contracts";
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
  penOwnerEpoch,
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

const EMPTY_INLINE_TOOL_IMAGE_ATOM = Atom.make(
  AsyncResult.initial<Goat2InlineToolOutputImageResult, never>(false),
).pipe(Atom.withLabel("mobile:inline-tool-image:empty"));

type InlineToolImageClient = {
  readonly [GOAT2_INLINE_TOOL_OUTPUT_IMAGE_METHOD]?: (
    input: Goat2InlineToolOutputImageInput,
  ) => Effect.Effect<Goat2InlineToolOutputImageResult, unknown>;
};

const goat2InlineToolImageAtom = Atom.family((key: string) => {
  const [environmentId, threadId, itemId, index] = JSON.parse(key) as [
    EnvironmentId,
    string,
    string,
    number,
  ];
  return connectionAtomRuntime
    .atom((get) => {
      const session = get(environmentSession.transportSessionValueAtom(environmentId));
      if (session._tag !== "Some") {
        return Effect.succeed<Goat2InlineToolOutputImageResult>({ status: "error" });
      }
      const method = (session.value.client as unknown as InlineToolImageClient)[
        GOAT2_INLINE_TOOL_OUTPUT_IMAGE_METHOD
      ];
      if (typeof method !== "function") {
        return Effect.succeed<Goat2InlineToolOutputImageResult>({ status: "error" });
      }
      return method({ threadId, itemId, index }).pipe(
        Effect.catch(() => Effect.succeed<Goat2InlineToolOutputImageResult>({ status: "error" })),
      );
    })
    .pipe(Atom.setIdleTTL(5 * 60_000), Atom.withLabel("mobile:goat2-inline-tool-image"));
});

const MAX_PEN_AUTO_RESIGN_RETRIES = 1;
const DEFAULT_PEN_AUTO_RESIGN_MAX_ENTRIES = 256;
const DEFAULT_PEN_AUTO_RESIGN_TTL_MS = 15 * 60_000;

interface PenAutoResignState {
  readonly count: number;
  readonly explicitRetryUrl: string | null;
  readonly expiresAt: number;
}

const penAutoResignStateUnder = new WeakMap<object, Map<string, PenAutoResignState>>();
let penAutoResignMaxEntries = DEFAULT_PEN_AUTO_RESIGN_MAX_ENTRIES;
let penAutoResignTtlMs = DEFAULT_PEN_AUTO_RESIGN_TTL_MS;

function isPenAutoResignRetryableError(cause: unknown): boolean {
  return (
    cause instanceof PenAssetHttpError &&
    (cause.status === 401 || cause.status === 403 || cause.status === 404)
  );
}

function prunePenAutoResignMap(
  registry: object,
  map: Map<string, PenAutoResignState>,
  now: number,
  options?: { readonly deleteIfEmpty?: boolean },
): void {
  for (const [key, entry] of map) {
    if (entry.expiresAt <= now) {
      map.delete(key);
    }
  }
  while (map.size > penAutoResignMaxEntries) {
    const oldestKey = map.keys().next().value;
    if (oldestKey === undefined) break;
    map.delete(oldestKey);
  }
  if (options?.deleteIfEmpty && map.size === 0) {
    penAutoResignStateUnder.delete(registry);
  }
}

function getPenAutoResignState(
  registry: object,
  resourceKey: string,
  now = Date.now(),
): PenAutoResignState | undefined {
  const map = penAutoResignStateUnder.get(registry);
  if (map === undefined) return undefined;
  prunePenAutoResignMap(registry, map, now, { deleteIfEmpty: true });
  const entry = map.get(resourceKey);
  if (entry === undefined) return undefined;
  // Refresh LRU recency without extending expiration so active assets resist eviction.
  map.delete(resourceKey);
  map.set(resourceKey, entry);
  return entry;
}

function setPenAutoResignState(
  registry: object,
  resourceKey: string,
  state: { readonly count: number; readonly explicitRetryUrl: string | null },
  now = Date.now(),
): void {
  let map = penAutoResignStateUnder.get(registry);
  if (map === undefined) {
    map = new Map();
    penAutoResignStateUnder.set(registry, map);
  }
  prunePenAutoResignMap(registry, map, now);
  map.delete(resourceKey);
  map.set(resourceKey, {
    ...state,
    expiresAt: now + penAutoResignTtlMs,
  });
  while (map.size > penAutoResignMaxEntries) {
    const oldestKey = map.keys().next().value;
    if (oldestKey === undefined) break;
    map.delete(oldestKey);
  }
}

function deletePenAutoResignState(
  registry: object,
  resourceKey: string,
  now = Date.now(),
): void {
  const map = penAutoResignStateUnder.get(registry);
  if (map === undefined) return;
  map.delete(resourceKey);
  prunePenAutoResignMap(registry, map, now, { deleteIfEmpty: true });
}

export function getPenAutoResignTrackedCountForTests(registry: object): number {
  return penAutoResignStateUnder.get(registry)?.size ?? 0;
}

export function setPenAutoResignLimitsForTests(limits?: {
  readonly maxEntries?: number;
  readonly ttlMs?: number;
}): void {
  penAutoResignMaxEntries =
    limits?.maxEntries !== undefined && Number.isFinite(limits.maxEntries)
      ? Math.max(1, Math.floor(limits.maxEntries))
      : DEFAULT_PEN_AUTO_RESIGN_MAX_ENTRIES;
  penAutoResignTtlMs =
    limits?.ttlMs !== undefined && Number.isFinite(limits.ttlMs)
      ? Math.max(1, Math.floor(limits.ttlMs))
      : DEFAULT_PEN_AUTO_RESIGN_TTL_MS;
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

/**
 * One resolved Pen asset (a cached file or a loopback media URL). The phone key reference and its epoch
 * (penOwnerEpoch, raised when that key is signed out) are part of the key, so a machine given back its own key, or a
 * new account under the same reference, never gets a URL resolved with a signed-out key.
 */
export class PenAssetFileKey implements Equal.Equal {
  readonly ownerEpoch: number;
  constructor(
    readonly target: Goat2PenConnectionTarget,
    readonly relativeUrl: string,
    readonly sourceAtom: Atom.Atom<unknown> | null,
    readonly resourceKey: string | null,
    readonly initialPriority: PenHttpPriority = "normal",
    readonly mediaKind?: PenMediaKind,
  ) {
    this.ownerEpoch = penOwnerEpoch(target.phoneKeyRef);
  }
  [Equal.symbol](that: unknown): boolean {
    return (
      that instanceof PenAssetFileKey &&
      that.target.nodeId === this.target.nodeId &&
      that.target.noisePub === this.target.noisePub &&
      that.target.phoneKeyRef === this.target.phoneKeyRef &&
      that.ownerEpoch === this.ownerEpoch &&
      that.relativeUrl === this.relativeUrl &&
      that.sourceAtom === this.sourceAtom &&
      that.resourceKey === this.resourceKey
    );
  }
  [Hash.symbol](): number {
    return Hash.string(
      `${this.target.nodeId}\u0000${this.target.noisePub}\u0000${this.target.phoneKeyRef}\u0000${this.ownerEpoch}\u0000${this.relativeUrl}\u0000${this.resourceKey ?? ""}`,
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
            deletePenAutoResignState(get.registry, key.resourceKey);
          }
        }),
      ),
      Effect.tapError((cause) =>
        Effect.sync(() => {
          if (
            key.sourceAtom !== null &&
            key.resourceKey !== null &&
            isPenAutoResignRetryableError(cause)
          ) {
            const current = getPenAutoResignState(get.registry, key.resourceKey);
            if (current?.explicitRetryUrl === key.relativeUrl) {
              setPenAutoResignState(get.registry, key.resourceKey, {
                count: MAX_PEN_AUTO_RESIGN_RETRIES,
                explicitRetryUrl: null,
              });
              return;
            }
            const count = current?.count ?? 0;
            if (count < MAX_PEN_AUTO_RESIGN_RETRIES) {
              setPenAutoResignState(get.registry, key.resourceKey, {
                count: count + 1,
                explicitRetryUrl: null,
              });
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
      setPenAutoResignState(options.registry, options.resourceKey, {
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
        deletePenAutoResignState(options.registry, options.resourceKey);
      }
      return localUri;
    } catch (error) {
      if (
        options?.registry !== undefined &&
        options.resourceKey !== undefined &&
        !isPenAutoResignRetryableError(error)
      ) {
        const current = getPenAutoResignState(options.registry, options.resourceKey);
        if (current?.explicitRetryUrl === relativeUrl) {
          deletePenAutoResignState(options.registry, options.resourceKey);
        }
      }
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
  const shouldResolveInlineToolImage =
    environmentId !== null &&
    connectionPhase === "connected" &&
    resource !== null &&
    resource._tag === "tool-output-image" &&
    derived._tag === "Failure" &&
    derived.reason === "failed";
  const inlineToolImage = useAtomValue(
    shouldResolveInlineToolImage
      ? goat2InlineToolImageAtom(
          JSON.stringify([environmentId, resource.threadId, resource.itemId, resource.index]),
        )
      : EMPTY_INLINE_TOOL_IMAGE_ATOM,
  );
  const resolvedDerived: AssetUrlState = shouldResolveInlineToolImage
    ? inlineToolImage._tag === "Success"
      ? inlineToolImage.value.status === "inline"
        ? {
            _tag: "Success",
            url: inlineToolImage.value.dataUrl,
            expiresAt: Number.MAX_SAFE_INTEGER,
          }
        : inlineToolImage.value.status === "error"
          ? { _tag: "Failure", reason: "failed" }
          : { _tag: "Failure", reason: "tool-image-unavailable" }
      : inlineToolImage._tag === "Failure"
        ? { _tag: "Failure", reason: "failed" }
        : { _tag: "Loading" }
    : derived;
  const isInlineDataUrl =
    resolvedDerived._tag === "Success" && resolvedDerived.url.startsWith("data:");
  const needsPenCache =
    resolvedDerived._tag === "Success" &&
    !isInlineDataUrl &&
    (isPenHttpUrl(resolvedDerived.url) || penTarget !== null);
  const penRelativeUrl = needsPenCache ? safePenRequestPath(resolvedDerived.url) : null;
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
  if (!needsPenCache) return resolvedDerived;
  if (penTarget === null || penRelativeUrl === null) {
    return { _tag: "Failure", reason: "disconnected" };
  }
  if (penAsset._tag === "Success") {
    return { ...resolvedDerived, url: penAsset.value };
  }
  if (penAsset._tag === "Failure") {
    return result.waiting ? { _tag: "Loading" } : { _tag: "Failure", reason: "failed" };
  }
  const cachedUri = peekPenMediaStreamUrl(penTarget, penRelativeUrl);
  return cachedUri !== null ? { ...resolvedDerived, url: cachedUri } : { _tag: "Loading" };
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
    deletePenAutoResignState(registry, resourceKey);
    if (result._tag === "Failure" && resource._tag === "tool-output-image") {
      const nextConnection = registry.get(connectionAtom);
      if (nextConnection._tag === "Some") {
        const transport = registry.get(environmentSession.transportSessionValueAtom(environmentId));
        const method =
          transport._tag === "Some"
            ? (transport.value.client as unknown as InlineToolImageClient)[
                GOAT2_INLINE_TOOL_OUTPUT_IMAGE_METHOD
              ]
            : undefined;
        if (typeof method === "function") {
          const inline = await Effect.runPromise(
            method({
              threadId: resource.threadId,
              itemId: resource.itemId,
              index: resource.index,
            }).pipe(
              Effect.catch(() =>
                Effect.succeed<Goat2InlineToolOutputImageResult>({ status: "unavailable" }),
              ),
            ),
          );
          if (inline.status === "inline") return inline.dataUrl;
        }
      }
    }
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
