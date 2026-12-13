import { resolveFilesystemReadAccess } from "@goat2/client-runtime/state/filesystem";
import { useEnvironmentPresentation } from "../state/presentation";
import { useEnvironmentQuery } from "../state/query";
import { resolveMobileMarkdownMediaSource } from "../lib/markdownMediaSource";
import { loopbackRouteKey, mobileMediaConnection } from "../lib/environmentMediaUri";
import { resolveAssetUrl } from "@goat2/client-runtime/state/assets";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { MarkdownImageSourceResolver } from "./SelectableMarkdownText.types";
import { normalizeNativeMarkdownUrl } from "../lib/markdownLinks";
import { useCallback, useMemo } from "react";
import * as Option from "effect/Option";

import { assetEnvironment } from "../state/assets";
import { environmentSession, usePreparedConnection } from "../state/session";
import { useAtomQueryRunner } from "../state/use-atom-query-runner";
import {
  fetchPenAssetToCache,
  isPenHttpUrl,
  isPenTarget,
} from "../connection/penHttpTunnel";
import {
  NonRetryableMarkdownImageError,
  OfflineMarkdownImageError,
} from "./useRetryingImageSource";

export function useMarkdownImageSource(props: {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
  readonly workspaceRoot: string | null;
  readonly captured?: boolean;
}): MarkdownImageSourceResolver {
  const { environmentId, threadId, workspaceRoot, captured } = props;
  const connection = usePreparedConnection(environmentId);
  const environment = useEnvironmentPresentation(environmentId);
  const connectionPhase = environment.presentation?.connection.phase;
  const session = useEnvironmentQuery(
    environmentId === null ? null : environmentSession.sessionStateAtom(environmentId),
  );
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
      if (media?.access === "unavailable" && media.reason) {
        throw new NonRetryableMarkdownImageError(media.reason);
      }
      if (captured || media === null || media.access === "unavailable") {
        throw new NonRetryableMarkdownImageError("Markdown image is unavailable");
      }
      if (
        environmentId === null ||
        !fileAccess.canReadFiles ||
        httpBaseUrl === null ||
        connectionPhase === "offline" ||
        connectionPhase === "error" ||
        connectionPhase === "unsupported" ||
        connectionPhase === "reconnecting"
      ) {
        throw new OfflineMarkdownImageError("Markdown image is unavailable while disconnected");
      }
      const result = await createUrl({ environmentId, input: { resource: media.resource } });
      if (result._tag !== "Success") throw new Error("Could not authorize Markdown image");
      if (Option.isSome(connection) && isPenTarget(connection.value.target)) {
        const localUri = await fetchPenAssetToCache({
          target: connection.value.target,
          relativeUrl: result.value.relativeUrl,
        });
        return { uri: localUri };
      }
      const uri = resolveAssetUrl(httpBaseUrl, result.value.relativeUrl);
      if (uri === null || isPenHttpUrl(uri)) {
        throw new NonRetryableMarkdownImageError("Markdown image URL is invalid");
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
