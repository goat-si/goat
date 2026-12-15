import {
  type ConnectionTarget,
  resolveEnvironmentLoopbackUrl,
} from "@goat2/client-runtime/connection";
import type { ResolveMediaSourceInput } from "@goat2/client-runtime/media-source";
import type { EnvironmentId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { useEffect, useState } from "react";

import {
  classifyPenMediaKind,
  extractPenRequestPath,
  fetchPenAssetToCache,
  isPenHttpUrl,
  isPenTarget,
  peekPenMediaStreamUrl,
  penOwnerEpoch,
  resolvePenMediaStreamUrl,
} from "../connection/penHttpTunnel";
import { appAtomRegistry } from "../state/atom-registry";
import { environmentSession, usePreparedConnection } from "../state/session";
import { normalizeNativeMarkdownUrl } from "./markdownLinks";
import type { MediaActionsSource } from "./mediaActionsSource";

type PreparedConnection = Option.Option<{
  readonly target: ConnectionTarget;
  readonly httpBaseUrl: string;
}>;

function resolveMobileLoopbackUrl(
  environment: ReturnType<typeof mobileMediaConnection>,
  url: string,
) {
  const routed = resolveEnvironmentLoopbackUrl({
    connection: environment.connection,
    isDesktopRenderer: false,
    url,
  });
  if (
    routed._tag === "Unreachable" &&
    environment.connection !== null &&
    isPenTarget(environment.connection.target) &&
    routed.reason.includes("pen.invalid")
  ) {
    let address = url;
    try {
      address = new URL(url).host;
    } catch {
      // Keep original URL string.
    }
    const label = environment.connection.target.label;
    return {
      _tag: "Unreachable" as const,
      reason: `${address} is on ${label}, which this device reaches over Pen. Open it in ${label}'s browser instead.`,
    };
  }
  return routed;
}

/** Media from an environment: its loopback servers live on that machine, never on this phone. */
export function mobileMediaConnection(
  connection: PreparedConnection,
): NonNullable<ResolveMediaSourceInput["environmentConnection"]> {
  const prepared = Option.getOrNull(connection);
  return {
    connection:
      prepared === null ? null : { target: prepared.target, httpBaseUrl: prepared.httpBaseUrl },
    isDesktopRenderer: false,
    normalizeUri: normalizeNativeMarkdownUrl,
  };
}

/**
 * What a resolved Pen media URI was resolved for: the source URL, the machine, the phone key reference and its epoch
 * (penOwnerEpoch, raised when that key is signed out). A URI is shown only while all four still hold, so a URI resolved
 * with a signed-out key is never shown again.
 */
export function penMediaStateKey(
  url: string,
  target: { readonly nodeId: string; readonly phoneKeyRef: string; readonly noisePub: string },
): string {
  return JSON.stringify([url, target.nodeId, target.noisePub, target.phoneKeyRef, penOwnerEpoch(target.phoneKeyRef)]);
}

/** Where this phone loads a media URL from the environment, following reconnects. */
export function useEnvironmentMediaUri(
  environmentId: EnvironmentId | null,
  uri: string,
  kindHint?: "image" | "video",
): { readonly uri: string | null; readonly reason?: string; readonly loading?: boolean } {
  const prepared = usePreparedConnection(environmentId);
  const environment = mobileMediaConnection(prepared);
  const url = normalizeNativeMarkdownUrl(uri);
  const isPenUrl = environmentId !== null && isPenHttpUrl(url);
  const penTarget =
    isPenUrl && Option.isSome(prepared) && isPenTarget(prepared.value.target)
      ? prepared.value.target
      : null;
  const stateKey = penTarget === null ? null : penMediaStateKey(url, penTarget);
  const [penState, setPenState] = useState<{
    readonly key: string;
    readonly uri: string | null;
    readonly reason?: string;
  } | null>(null);

  useEffect(() => {
    if (penTarget === null || stateKey === null) return;
    const controller = new AbortController();
    const relativeUrl = extractPenRequestPath(url);
    const load =
      (kindHint ?? classifyPenMediaKind(relativeUrl)) === "video"
        ? resolvePenMediaStreamUrl({
            target: penTarget,
            relativeUrl,
            signal: controller.signal,
          })
        : fetchPenAssetToCache({
            target: penTarget,
            relativeUrl,
            signal: controller.signal,
          });
    void load
      .then((localUri) => {
        if (!controller.signal.aborted) {
          setPenState({ key: stateKey, uri: localUri });
        }
      })
      .catch((error: unknown) => {
        if (!controller.signal.aborted) {
          setPenState({
            key: stateKey,
            uri: null,
            reason: error instanceof Error ? error.message : "Could not load media over Pen.",
          });
        }
      });
    return () => controller.abort();
  }, [penTarget, url, kindHint, stateKey]);

  if (environmentId === null) return { uri: url };
  if (isPenUrl) {
    if (penTarget === null) {
      return { uri: null, reason: "This computer isn't connected." };
    }
    if (penState !== null && penState.key === stateKey) {
      return penState.reason !== undefined
        ? { uri: penState.uri, reason: penState.reason }
        : { uri: penState.uri };
    }
    const cachedUri = peekPenMediaStreamUrl(penTarget, url);
    if (cachedUri !== null) {
      return { uri: cachedUri };
    }
    return { uri: null, loading: true };
  }
  const routed = resolveMobileLoopbackUrl(environment, url);
  return routed._tag === "Open" ? { uri: routed.url } : { uri: null, reason: routed.reason };
}
/** The connection at this moment, for taps; rendering subscribes through usePreparedConnection. */
export function readMobileMediaConnection(environmentId: EnvironmentId) {
  return mobileMediaConnection(
    appAtomRegistry.get(environmentSession.preparedConnectionValueAtom(environmentId)),
  );
}
/** Share and save act on the routed address, and on nothing when this phone cannot reach it. */
export function routedActionsSource(
  source: MediaActionsSource | undefined,
  routedUri: string | null,
): MediaActionsSource | undefined {
  if (source === undefined || !("uri" in source)) return source;
  return routedUri === null ? undefined : { ...source, uri: routedUri };
}
/** Routes a tapped URL from the environment with the connection at this moment. */
export function routeMobileMediaUrl(environmentId: EnvironmentId, url: string) {
  const environment = readMobileMediaConnection(environmentId);
  return resolveMobileLoopbackUrl(environment, environment.normalizeUri(url));
}
/**
 * Where this environment's loopback addresses lead now, for a source that is one; null for a
 * source that loads where it points. Every loopback image shares it, so it changes on a reconnect
 * that moves them and not when another image arrives.
 */
export function loopbackRouteKey(
  environment: ReturnType<typeof mobileMediaConnection>,
  href: string,
): string | null {
  const url = environment.normalizeUri(href);
  const routed = resolveMobileLoopbackUrl(environment, url);
  if (routed._tag === "Unreachable") return "unreachable";
  return routed.url === url ? null : new URL(routed.url).hostname;
}
