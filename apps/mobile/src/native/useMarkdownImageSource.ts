import { isPenUrl, penNodeIdFromUrl } from "@goat/client-runtime/connection/pen-transport";
import { resolveFilesystemReadAccess } from "@goat/client-runtime/state/filesystem";
import { useEnvironmentPresentation } from "../state/presentation";
import { useEnvironmentQuery } from "../state/query";
import { resolveMobileMarkdownMediaSource } from "../lib/markdownMediaSource";
import { loopbackRouteKey, mobileMediaConnection } from "../lib/environmentMediaUri";
import { resolveAssetUrl } from "@goat/client-runtime/state/assets";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import type { MarkdownImageSourceResolver } from "./SelectableMarkdownText.types";
import { normalizeNativeMarkdownUrl } from "../lib/markdownLinks";
import { useCallback, useMemo } from "react";
import * as Option from "effect/Option";

import { assetEnvironment } from "../state/assets";
import { environmentSession, usePreparedConnection } from "../state/session";
import { useAtomQueryRunner } from "../state/use-atom-query-runner";

const PEN_IMAGE_CACHE_DIRECTORY = "goat-pen-images";
const MAX_PEN_IMAGE_BYTES = 32 * 1024 * 1024;
const inFlightPenImages = new Map<string, Promise<string>>();
let nextPartNonce = 0;

function makePartNonce(): string {
  nextPartNonce += 1;
  const suffix = Math.random().toString(36).slice(2, 10);
  return `${nextPartNonce.toString(36)}-${suffix}`;
}

function penImageCacheFileName(url: string): string {
  // FNV-1a 64-bit hex digest keeps filenames short, safe, and deterministic across renders.
  let hash = 0xcbf29ce484222325n;
  const prime = 0x100000001b3n;
  for (let i = 0; i < url.length; i += 1) {
    hash ^= BigInt(url.charCodeAt(i));
    hash = (hash * prime) & 0xffffffffffffffffn;
  }
  return `pen-img-${hash.toString(16).padStart(16, "0")}`;
}

export async function fetchPenImageToCacheFile(
  url: string,
  bearerToken: string | undefined,
): Promise<string> {
  const existing = inFlightPenImages.get(url);
  if (existing !== undefined) return existing;

  const task = (async () => {
    const { getMobilePenTransport } = await import("../connection/pen-transport");
    const penTransport = getMobilePenTransport();
    if (penTransport === null) {
      throw new Error("Pen transport is unavailable on this device.");
    }
    const { Directory, File, Paths } = await import("expo-file-system");
    const cacheDir = new Directory(Paths.cache, PEN_IMAGE_CACHE_DIRECTORY);
    cacheDir.create({ idempotent: true, intermediates: true });
    const targetName = penImageCacheFileName(url);
    const targetFile = new File(cacheDir, targetName);
    if (targetFile.exists && targetFile.size > 0) {
      return targetFile.uri;
    }
    const nodeId = penNodeIdFromUrl(url);
    const token =
      bearerToken ?? (nodeId === null ? undefined : penTransport.getPeerBearerToken(nodeId));
    const partFile = new File(cacheDir, `${targetName}.${makePartNonce()}.part`);
    partFile.create({ overwrite: true });
    const handle = partFile.open();
    let handleClosed = false;
    const closeHandle = () => {
      if (handleClosed) return;
      handleClosed = true;
      handle.close();
    };
    let promoted = false;
    try {
      const head = await penTransport.fetchToSink(
        url,
        token === undefined ? undefined : { headers: { Authorization: `Bearer ${token}` } },
        {
          cap: MAX_PEN_IMAGE_BYTES,
          write: (chunk) => handle.writeBytes(chunk),
        },
      );
      if (head.status !== 200) {
        throw new Error(`Could not fetch Markdown image over Pen (${head.status}).`);
      }
      closeHandle();
      await partFile.move(targetFile, { overwrite: true });
      promoted = true;
      return targetFile.uri;
    } finally {
      closeHandle();
      if (!promoted) {
        try {
          if (partFile.exists) partFile.delete();
        } catch {}
      }
    }
  })().finally(() => {
    inFlightPenImages.delete(url);
  });

  inFlightPenImages.set(url, task);
  return task;
}

export function useMarkdownImageSource(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId | null;
  readonly workspaceRoot: string | null;
  readonly captured?: boolean;
}): MarkdownImageSourceResolver {
  const { environmentId, threadId, workspaceRoot, captured } = props;
  const connection = usePreparedConnection(environmentId);
  const environment = useEnvironmentPresentation(environmentId);
  const connectionPhase = environment.presentation?.connection.phase;
  const session = useEnvironmentQuery(environmentSession.sessionStateAtom(environmentId));
  const fileAccess = resolveFilesystemReadAccess({
    isCatalogReady: environment.isReady,
    connection: environment.presentation?.connection ?? null,
    session: session.data,
    sessionError: session.error,
  });
  const httpBaseUrl = Option.isSome(connection) ? connection.value.httpBaseUrl : null;
  const createUrl = useAtomQueryRunner(assetEnvironment.createUrl, { reportFailure: false });
  const resolve = useCallback<MarkdownImageSourceResolver>(
    async (image) => {
      const media = resolveMobileMarkdownMediaSource(image.href, {
        threadId: threadId ?? undefined,
        workspaceRoot,
        imageEmbed: true,
        environmentConnection: mobileMediaConnection(connection),
      });
      if (media?.access === "direct") return { uri: normalizeNativeMarkdownUrl(media.uri) };
      if (media?.access === "unavailable" && media.reason) throw new Error(media.reason);
      if (
        captured ||
        !fileAccess.canReadFiles ||
        media === null ||
        media.access === "unavailable" ||
        httpBaseUrl === null ||
        connectionPhase === "offline" ||
        connectionPhase === "error" ||
        connectionPhase === "unsupported" ||
        connectionPhase === "reconnecting"
      )
        throw new Error("Markdown image is unavailable");
      const result = await createUrl({ environmentId, input: { resource: media.resource } });
      if (result._tag !== "Success") throw new Error("Could not authorize Markdown image");
      const uri = resolveAssetUrl(httpBaseUrl, result.value.relativeUrl);
      if (uri === null) throw new Error("Markdown image URL is invalid");
      if (isPenUrl(uri)) {
        const bearerToken =
          Option.isSome(connection) && connection.value.httpAuthorization?._tag === "Bearer"
            ? connection.value.httpAuthorization.token
            : undefined;
        return { uri: await fetchPenImageToCacheFile(uri, bearerToken) };
      }
      return { uri };
    },
    [
      captured,
      connection,
      fileAccess.canReadFiles,
      connectionPhase,
      createUrl,
      environmentId,
      httpBaseUrl,
      threadId,
      workspaceRoot,
    ],
  );
  return useMemo(
    () =>
      Object.assign((image: Parameters<MarkdownImageSourceResolver>[0]) => resolve(image), {
        routeKey: (href: string) => loopbackRouteKey(mobileMediaConnection(connection), href),
      }),
    [connection, resolve],
  );
}
